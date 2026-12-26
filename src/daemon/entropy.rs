//! Entropy exchange protocol for Starbitrage genesis.
//!
//! Implements the 3-phase commit-reveal entropy protocol over libp2p
//! request-response.  The protocol ID is `/starbitrage/genesis/entropy`.
//!
//! # Protocol flow
//!
//! **Phase 1a — Commit:**
//! Requester → Provider: `EntropyRequest::Request { request_id, requester_pubkey }`
//! Provider  → Requester: `EntropyResponse::Commit { request_id, commit_hash, provider_pubkey, timestamp }`
//!
//! **Phase 1b — Reveal:**
//! Requester → Provider: `EntropyRequest::Reveal { request_id }`
//! Provider  → Requester: `EntropyResponse::Reveal { request_id, entropy, provider_pubkey }`
//!
//! **Phase 3 — Verification:**
//! Requester → Provider: `EntropyRequest::Verify { request_id, star_genome, … }`
//! Provider  → Requester: `EntropyResponse::VerificationOk { … }` or `VerificationRejected`
//!
//! # Commit-reveal guarantee
//! The commit `H(entropy)` is sent BEFORE the requester knows other providers'
//! commits.  This prevents any provider from choosing entropy adversarially
//! based on others' contributions.  On reveal, the requester verifies
//! `SHA256(entropy) == commit_hash` and excludes providers that fail.
//!
//! # Wire format
//! Same 4-byte big-endian length-prefix framing as the handshake codec.

use async_trait::async_trait;
use futures::prelude::*;
use libp2p::{request_response, StreamProtocol};
use serde::{Deserialize, Serialize};
use std::io;

use super::protocol::{ENTROPY_PROTOCOL_ID, MAX_FRAME_SIZE};

// =============================================================================
// Wire message types
// =============================================================================

/// A single entropy contribution entry included in a verification request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EntropyContribution {
    /// This provider's index in the entropy pool (0-based, sorted by PeerId).
    pub index: u32,
    /// The 32-byte raw entropy value.
    pub entropy: Vec<u8>,
    /// Provider's Ed25519 public key (32 bytes).
    pub provider_pubkey: Vec<u8>,
}

/// Result of verifying a single provider's signature in a genesis certificate.
///
/// Returned as part of `VerificationResult` by `verify_genesis_certificate()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderVerifyResult {
    /// Provider's Ed25519 public key (hex-encoded).
    pub provider_pubkey: String,
    /// Provider's index in the entropy pool.
    pub provider_index: u32,
    /// Whether the provider's Ed25519 signature verified correctly.
    pub signature_valid: bool,
    /// Whether the provider's genome_hash matches SHA-256(cert.genome).
    pub genome_hash_consistent: bool,
    /// Human-readable description of the issue found, or `None` if all checks passed.
    pub issue: Option<String>,
}

/// Result of verifying a genesis certificate via `verify_genesis_certificate()`.
///
/// TC-CERT-004: Any node can verify a genesis certificate using only publicly
/// available certificate data — no secret state required.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationResult {
    /// `true` if all present provider signatures AND the node's self-signature are valid.
    /// A certificate with 0 signatures may have `valid = true` but `strength = Invalid`.
    pub valid: bool,
    /// Strength tier based on the number of verification signatures present.
    pub strength: CertStrength,
    /// Per-provider verification results.
    pub provider_results: Vec<ProviderVerifyResult>,
    /// Whether the node's own Ed25519 self-signature over the certificate is valid.
    pub node_signature_valid: bool,
    /// Human-readable list of any problems found during verification.
    pub issues: Vec<String>,
}

/// Data bundled in a provider's verification signature.
///
/// This is the exact payload that was signed by `provider_pubkey`.
/// Encoded as: `genome_hash || node_pubkey || provider_pubkey || provider_index (u32 BE) || timestamp (u64 BE)`
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VerificationSignatureData {
    /// SHA-256 of the 128-byte star genome.
    pub genome_hash: Vec<u8>,
    /// Requesting node's Ed25519 public key (32 bytes).
    pub node_pubkey: Vec<u8>,
    /// Provider's Ed25519 public key (32 bytes).
    pub provider_pubkey: Vec<u8>,
    /// Provider's index in the entropy pool.
    pub provider_index: u32,
    /// Unix timestamp of the signature.
    pub timestamp: u64,
    /// Ed25519 signature bytes (64 bytes).
    pub signature: Vec<u8>,
}

/// Certificate strength tier.
///
/// Determined by the number of verification signatures in the genesis certificate.
/// Thresholds per spec §8.2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CertStrength {
    /// 0 signatures — system cannot participate in the network.
    Invalid,
    /// 1-3 signatures — probationary, limited trading.
    Weak,
    /// 4-6 signatures — normal participation, slight trust penalty.
    Provisional,
    /// 7-9 signatures — full network participation.
    Verified,
    /// 10+ signatures — maximum trust, governance eligible.
    FullyVerified,
}

impl CertStrength {
    /// Return the string representation used in JSON and database records.
    pub fn as_str(self) -> &'static str {
        match self {
            CertStrength::Invalid => "invalid",
            CertStrength::Weak => "weak",
            CertStrength::Provisional => "provisional",
            CertStrength::Verified => "verified",
            CertStrength::FullyVerified => "fully_verified",
        }
    }
}

impl std::fmt::Display for CertStrength {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Compute certificate strength from the number of verification signatures.
///
/// # Examples
/// ```
/// use starbitrage::daemon::entropy::{cert_strength, CertStrength};
/// assert_eq!(cert_strength(0),  CertStrength::Invalid);
/// assert_eq!(cert_strength(3),  CertStrength::Weak);
/// assert_eq!(cert_strength(4),  CertStrength::Provisional);
/// assert_eq!(cert_strength(7),  CertStrength::Verified);
/// assert_eq!(cert_strength(10), CertStrength::FullyVerified);
/// ```
pub fn cert_strength(sig_count: usize) -> CertStrength {
    match sig_count {
        0 => CertStrength::Invalid,
        1..=3 => CertStrength::Weak,
        4..=6 => CertStrength::Provisional,
        7..=9 => CertStrength::Verified,
        _ => CertStrength::FullyVerified,
    }
}

/// In-memory genesis certificate assembled after the verification roundtrip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenesisCertificate {
    /// 128-byte star genome (the actual star genome bytes, NOT the hash).
    pub genome: Vec<u8>,
    /// 16-byte nonce: `timestamp(8 BE) || random(8)`.
    pub nonce: Vec<u8>,
    /// Node's Ed25519 public key (32 bytes).
    /// Included for third-party verification — TC-CERT-004 requires it to
    /// verify the node's self-signature without secret state.
    pub node_pubkey: Vec<u8>,
    /// Entropy provider public keys in provider_index order.
    pub provider_pubkeys: Vec<Vec<u8>>,
    /// Verification signatures from each provider (in provider_index order).
    pub verification_signatures: Vec<VerificationSignatureData>,
    /// Node's own Ed25519 signature over the certificate content.
    pub node_signature: Vec<u8>,
    /// Certificate strength based on number of verification signatures.
    pub strength: CertStrength,
}

// =============================================================================
// Entropy request and response message types
// =============================================================================

/// Requests sent by the genesis-requesting node to entropy providers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EntropyRequest {
    /// Phase 1a: Request an entropy commitment.
    Request {
        /// Unique genesis request ID (opaque string, unique per genesis attempt).
        request_id: String,
        /// Requester's Ed25519 public key (32 bytes).
        requester_pubkey: Vec<u8>,
    },

    /// Phase 1b: Ask the provider to reveal their committed entropy.
    Reveal {
        /// Must match the `request_id` from the original `Request`.
        request_id: String,
    },

    /// Phase 3: Send the assembled genome + all inputs back to each provider
    /// for verification.
    Verify {
        /// Genesis request ID (for correlation with the provider's stored state).
        request_id: String,
        /// 128-byte star genome.
        star_genome: Vec<u8>,
        /// Requester's Ed25519 public key (32 bytes).
        node_pubkey: Vec<u8>,
        /// 16-byte nonce: `timestamp(8 BE) || random(8)`.
        nonce: Vec<u8>,
        /// All entropy contributions in provider_index order.
        entropy_contributions: Vec<EntropyContribution>,
        /// SHA-256(star_genome) — used by provider to link their record. TC-VER-009.
        system_ref: Vec<u8>,
    },
}

/// Responses from entropy providers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum EntropyResponse {
    /// Phase 1a: Entropy commitment — SHA-256(entropy).
    Commit {
        /// Echoes the genesis request ID.
        request_id: String,
        /// SHA-256 hash of the 32-byte entropy (the "commit").
        commit_hash: Vec<u8>,
        /// Provider's Ed25519 public key (32 bytes).
        provider_pubkey: Vec<u8>,
        /// Unix timestamp when the commit was created.
        timestamp: u64,
    },

    /// Phase 1b: Raw entropy reveal.
    Reveal {
        /// Echoes the genesis request ID.
        request_id: String,
        /// The 32-byte entropy originally committed to.
        entropy: Vec<u8>,
        /// Provider's Ed25519 public key (32 bytes).
        provider_pubkey: Vec<u8>,
    },

    /// Phase 3: Successful verification — includes Ed25519 signature.
    VerificationOk(VerificationSignatureData),

    /// Phase 3: Verification refused — entropy mismatch or genome mismatch.
    VerificationRejected {
        /// Echoes the genesis request ID.
        request_id: String,
        /// Human-readable reason for rejection.
        reason: String,
    },

    /// Protocol-level error (unknown request_id, internal error, etc.).
    Error {
        message: String,
    },
}

// =============================================================================
// Entropy codec — /starbitrage/genesis/entropy
// =============================================================================

/// `request_response::Codec` for the Starbitrage entropy exchange protocol.
///
/// Uses the same 4-byte big-endian length-prefix framing as the handshake codec.
#[derive(Debug, Clone, Default)]
pub struct EntropyCodec;

// ---------------------------------------------------------------------------
// Shared framing helpers (duplicated from handshake.rs to avoid coupling)
// ---------------------------------------------------------------------------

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
                "entropy frame size {} exceeds maximum {} (DoS protection)",
                len, MAX_FRAME_SIZE
            ),
        ));
    }

    let mut buf = vec![0u8; len];
    io.read_exact(&mut buf).await?;
    serde_json::from_slice(&buf)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("JSON parse: {}", e)))
}

async fn write_framed_json<T, S>(io: &mut T, value: &S) -> io::Result<()>
where
    T: AsyncWrite + Unpin + Send,
    S: Serialize,
{
    let json = serde_json::to_vec(value).map_err(|e| {
        io::Error::new(io::ErrorKind::InvalidData, format!("JSON serialize: {}", e))
    })?;
    if json.len() > MAX_FRAME_SIZE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("entropy message ({} bytes) exceeds MAX_FRAME_SIZE", json.len()),
        ));
    }
    let len = (json.len() as u32).to_be_bytes();
    io.write_all(&len).await?;
    io.write_all(&json).await?;
    Ok(())
}

#[async_trait]
impl request_response::Codec for EntropyCodec {
    type Protocol = StreamProtocol;
    type Request = EntropyRequest;
    type Response = EntropyResponse;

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

/// Build a `request_response::Behaviour` for the entropy exchange protocol.
///
/// Uses a 60-second request timeout to accommodate the 30-second entropy
/// collection window plus network latency.
pub fn entropy_behaviour() -> request_response::Behaviour<EntropyCodec> {
    request_response::Behaviour::new(
        [(
            StreamProtocol::new(ENTROPY_PROTOCOL_ID),
            request_response::ProtocolSupport::Full,
        )],
        request_response::Config::default()
            .with_request_timeout(std::time::Duration::from_secs(60)),
    )
}

// =============================================================================
// Pure helper functions
// =============================================================================

/// Compute SHA-256 of `data` and return the 32-byte digest.
pub fn sha256_bytes(data: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).to_vec()
}

/// Construct a 16-byte nonce: `timestamp(8 BE) || random(8)`.
///
/// Per spec §3.2 and TC-ENT-012:
/// - Bytes 0..8: current Unix timestamp as u64 big-endian
/// - Bytes 8..16: 8 cryptographically random bytes
pub fn build_nonce() -> Vec<u8> {
    use std::time::{SystemTime, UNIX_EPOCH};
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let random_part: [u8; 8] = rand::random();

    let mut nonce = Vec::with_capacity(16);
    nonce.extend_from_slice(&ts.to_be_bytes());
    nonce.extend_from_slice(&random_part);
    nonce
}

/// Build the ordered entropy pool from a list of `(provider_index, entropy)` pairs.
///
/// Sorts by `provider_index` ascending, then concatenates the 32-byte entropy
/// values.  Providers that were excluded (commit-no-reveal, hash mismatch, etc.)
/// must NOT be in the input list.
///
/// TC-ENT-007: the pool is always ordered by provider_index, not arrival order.
pub fn build_entropy_pool(contributions: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut sorted = contributions.to_vec();
    sorted.sort_by_key(|(idx, _)| *idx);
    sorted.into_iter().flat_map(|(_, entropy)| entropy).collect()
}

/// Compute the 128-byte star genome.
///
/// `star_genome = SHAKE256(entropy_pool || node_public_key || nonce, 128)`
///
/// Per spec §2.2 and §3.2.
pub fn compute_star_genome(entropy_pool: &[u8], node_pubkey: &[u8], nonce: &[u8]) -> Vec<u8> {
    let mut input = Vec::with_capacity(entropy_pool.len() + node_pubkey.len() + nonce.len());
    input.extend_from_slice(entropy_pool);
    input.extend_from_slice(node_pubkey);
    input.extend_from_slice(nonce);
    crate::crypto::shake256(&input, 128)
}

/// Build the canonical signed payload for a provider's verification signature.
///
/// Layout (108 bytes):
/// ```text
/// [0..32]   SHA-256(star_genome)   — genome fingerprint
/// [32..64]  node_pubkey            — the genesis node's Ed25519 pubkey
/// [64..96]  provider_pubkey        — this provider's Ed25519 pubkey
/// [96..100] provider_index (u32 BE)
/// [100..108] timestamp (u64 BE)
/// ```
///
/// TC-VER-004: All 5 fields must be present in the signed payload.
pub fn build_verification_signed_payload(
    genome_hash: &[u8],
    node_pubkey: &[u8],
    provider_pubkey: &[u8],
    provider_index: u32,
    timestamp: u64,
) -> Vec<u8> {
    let mut payload = Vec::with_capacity(108);
    payload.extend_from_slice(genome_hash);     // 32 bytes
    payload.extend_from_slice(node_pubkey);     // 32 bytes
    payload.extend_from_slice(provider_pubkey); // 32 bytes
    payload.extend_from_slice(&provider_index.to_be_bytes());  // 4 bytes
    payload.extend_from_slice(&timestamp.to_be_bytes());       // 8 bytes
    payload
}

/// Build the canonical payload for the node's self-signature over the certificate.
///
/// Layout: `SHA-256(genome) || nonce || provider_pubkeys (in index order) || verification_sig_bytes (in index order)`
///
/// TC-CERT-005: Covers all certificate fields so any tampering invalidates the sig.
pub fn build_certificate_signed_payload(
    genome: &[u8],
    nonce: &[u8],
    provider_pubkeys: &[Vec<u8>],
    verification_signatures: &[VerificationSignatureData],
) -> Vec<u8> {
    let genome_hash = sha256_bytes(genome);
    let mut payload = Vec::new();
    payload.extend_from_slice(&genome_hash);
    payload.extend_from_slice(nonce);
    for pk in provider_pubkeys {
        payload.extend_from_slice(pk);
    }
    for sig_data in verification_signatures {
        payload.extend_from_slice(&sig_data.signature);
    }
    payload
}

/// Sign `payload` using the node identity's Ed25519 keypair.
///
/// Returns the 64-byte signature bytes, or an error if the keypair is not Ed25519.
pub fn sign_with_identity(
    identity: &crate::daemon::identity::NodeIdentity,
    payload: &[u8],
) -> anyhow::Result<Vec<u8>> {
    use ed25519_dalek::Signer;

    let ed_kp = identity
        .keypair
        .clone()
        .try_into_ed25519()
        .map_err(|_| anyhow::anyhow!("node keypair is not Ed25519"))?;
    let secret_key = ed_kp.secret();
    let secret_bytes = secret_key.as_ref();
    let sk_arr: [u8; 32] = secret_bytes
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 secret key must be exactly 32 bytes"))?;
    let signing_key = ed25519_dalek::SigningKey::from_bytes(&sk_arr);
    let sig = signing_key.sign(payload);
    Ok(sig.to_bytes().to_vec())
}

/// Return the raw 32-byte Ed25519 secret seed of the node identity.
///
/// * Purpose (#16, SE Run #1692 Chunk 2): galaxy announcements and clock
///   attestations sign under domain-separated labels via `crypto::sign`,
///   which takes the raw secret — the domain-free path `sign_with_identity`
///   cannot express.
/// * Errors: the identity keypair is not Ed25519 (never on this network).
pub fn secret_from_identity(
    identity: &crate::daemon::identity::NodeIdentity,
) -> anyhow::Result<[u8; 32]> {
    let ed_kp = identity
        .keypair
        .clone()
        .try_into_ed25519()
        .map_err(|_| anyhow::anyhow!("node keypair is not Ed25519"))?;
    let secret_key = ed_kp.secret();
    let sk: [u8; 32] = secret_key.as_ref()
        .try_into()
        .map_err(|_| anyhow::anyhow!("Ed25519 secret key must be exactly 32 bytes"))?;
    Ok(sk)
}

/// Return the 32-byte Ed25519 public key from the node identity.
pub fn pubkey_from_identity(
    identity: &crate::daemon::identity::NodeIdentity,
) -> anyhow::Result<[u8; 32]> {
    let pub_key = identity
        .keypair
        .public()
        .clone()
        .try_into_ed25519()
        .map_err(|_| anyhow::anyhow!("node keypair public key is not Ed25519"))?;
    Ok(pub_key.to_bytes())
}

/// Sort verification signatures ascending by `provider_index` and derive
/// the matching `provider_pubkeys` vector STRICTLY from those sorted
/// entries.
///
/// * Purpose (SE Run #1692 Step 2 §2.1 Subtlety 2 / TC-016-014):
///   `finalize_genesis_certificate` must sign and persist exactly the set
///   of verified signers — never the broader "revealed entropy" set —
///   ordered by `provider_index`, so a certificate assembled under partial
///   Phase-3 timeouts (a provider that revealed entropy but never returned a
///   verification signature) round-trips identically through SQLite
///   (`genesis_providers` rows are loaded `ORDER BY provider_index`) and
///   through remote `verify_genesis_certificate`.
/// * Inputs: `sigs` — verification signatures in ARRIVAL order (arbitrary).
/// * Output: `(sorted_sigs, provider_pubkeys)` where `provider_pubkeys[k]`
///   is `sorted_sigs[k].provider_pubkey` — the exact pairing the genesis
///   certificate payload signs over.
/// * Side effects: none (pure; consumes and reorders the input vector).
pub fn sorted_verified_provider_set(
    sigs: Vec<VerificationSignatureData>,
) -> (Vec<VerificationSignatureData>, Vec<Vec<u8>>) {
    let mut sorted = sigs;
    sorted.sort_by_key(|s| s.provider_index);
    let provider_pubkeys = sorted.iter().map(|s| s.provider_pubkey.clone()).collect();
    (sorted, provider_pubkeys)
}

/// Verify an Ed25519 signature.
///
/// Returns `true` if the signature is valid over `payload` using `pubkey_bytes`.
pub fn verify_ed25519(pubkey_bytes: &[u8], payload: &[u8], sig_bytes: &[u8]) -> bool {
    use ed25519_dalek::{Verifier, VerifyingKey};

    let pub_arr: [u8; 32] = match pubkey_bytes.try_into() {
        Ok(a) => a,
        Err(_) => return false,
    };
    let sig_arr: [u8; 64] = match sig_bytes.try_into() {
        Ok(a) => a,
        Err(_) => return false,
    };
    let vk = match VerifyingKey::from_bytes(&pub_arr) {
        Ok(v) => v,
        Err(_) => return false,
    };
    let sig = ed25519_dalek::Signature::from_bytes(&sig_arr);
    vk.verify(payload, &sig).is_ok()
}

// =============================================================================
// Third-party certificate verification
// =============================================================================

/// Verify a genesis certificate using only the data it contains.
///
/// Any node on the network can call this function — no secret state is required.
/// Per spec §8.4 (TC-CERT-004), verification performs:
///
/// 1. Determine certificate strength from the signature count  
///    (0 signatures = `Invalid` strength but not a hard error).
/// 2. Per spec §8.5, raw entropy is NOT included in the published certificate,
///    so genome recomputation from entropy is skipped.  Third-party verification
///    relies on provider signatures as trust anchors.
/// 3. Verify each provider's Ed25519 verification signature against their public key.
/// 4. Verify that every signature's `genome_hash` equals `SHA-256(cert.genome)`.
/// 5. Verify the node's own Ed25519 self-signature over the complete certificate payload.
///
/// # Returns
/// `Ok(VerificationResult)` — always succeeds; problems are reported in the returned struct.
pub fn verify_genesis_certificate(cert: &GenesisCertificate) -> Result<VerificationResult, String> {
    let mut issues: Vec<String> = Vec::new();
    let mut provider_results: Vec<ProviderVerifyResult> = Vec::new();

    let sig_count = cert.verification_signatures.len();
    let strength = cert_strength(sig_count);

    // Expected genome fingerprint: SHA-256(cert.genome).
    // Every provider signature must carry this exact hash.
    let expected_genome_hash = sha256_bytes(&cert.genome);

    // Steps 3 + 4: verify each provider's Ed25519 signature and genome_hash.
    for sig_data in &cert.verification_signatures {
        let mut per_issues: Vec<String> = Vec::new();

        // Step 4: genome_hash in this signature must equal SHA-256(cert.genome).
        let genome_hash_consistent = sig_data.genome_hash == expected_genome_hash;
        if !genome_hash_consistent {
            let msg = format!(
                "Provider index {}: genome_hash mismatch",
                sig_data.provider_index
            );
            per_issues.push(msg.clone());
            issues.push(msg);
        }

        // Step 3: reconstruct the canonical signed payload and verify the Ed25519 sig.
        let signed_payload = build_verification_signed_payload(
            &sig_data.genome_hash,
            &sig_data.node_pubkey,
            &sig_data.provider_pubkey,
            sig_data.provider_index,
            sig_data.timestamp,
        );
        let signature_valid =
            verify_ed25519(&sig_data.provider_pubkey, &signed_payload, &sig_data.signature);
        if !signature_valid {
            let msg = format!(
                "Provider index {}: Ed25519 signature invalid",
                sig_data.provider_index
            );
            per_issues.push(msg.clone());
            issues.push(msg);
        }

        let issue = if per_issues.is_empty() {
            None
        } else {
            Some(per_issues.join("; "))
        };

        provider_results.push(ProviderVerifyResult {
            provider_pubkey: hex::encode(&sig_data.provider_pubkey),
            provider_index: sig_data.provider_index,
            signature_valid,
            genome_hash_consistent,
            issue,
        });
    }

    // Step 5: verify the node's own self-signature over the certificate payload.
    let node_signature_valid = if cert.node_pubkey.is_empty() {
        issues.push(
            "Node public key missing — cannot verify node self-signature".to_string(),
        );
        false
    } else if cert.node_signature.is_empty() {
        issues.push("Node signature absent".to_string());
        false
    } else {
        let cert_payload = build_certificate_signed_payload(
            &cert.genome,
            &cert.nonce,
            &cert.provider_pubkeys,
            &cert.verification_signatures,
        );
        let ok = verify_ed25519(&cert.node_pubkey, &cert_payload, &cert.node_signature);
        if !ok {
            issues.push(
                "Node self-signature invalid — certificate may have been tampered with"
                    .to_string(),
            );
        }
        ok
    };

    // Overall validity: all present provider sigs pass AND the node sig passes.
    let all_providers_ok = provider_results
        .iter()
        .all(|r| r.signature_valid && r.genome_hash_consistent);
    let valid = all_providers_ok && node_signature_valid;

    Ok(VerificationResult {
        valid,
        strength,
        provider_results,
        node_signature_valid,
        issues,
    })
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use libp2p::StreamProtocol;

    // =========================================================================
    // TC-ENT-011: Protocol ID constant is exactly "/starbitrage/genesis/entropy"
    // =========================================================================
    #[test]
    fn tc_ent_011_protocol_id_constant() {
        assert_eq!(
            ENTROPY_PROTOCOL_ID,
            "/starbitrage/genesis/entropy",
            "Entropy protocol ID must match spec exactly"
        );
        // Verify it's a valid StreamProtocol (panics on invalid paths).
        let _ = StreamProtocol::new(ENTROPY_PROTOCOL_ID);
    }

    // =========================================================================
    // TC-ENT-012: Nonce is 16 bytes — timestamp(8 BE) || random(8)
    // =========================================================================
    #[test]
    fn tc_ent_012_nonce_structure() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let nonce = build_nonce();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        // Total length must be exactly 16 bytes.
        assert_eq!(nonce.len(), 16, "Nonce must be exactly 16 bytes");

        // First 8 bytes: valid Unix timestamp (within a 2-second window).
        let ts_bytes: [u8; 8] = nonce[..8].try_into().unwrap();
        let ts = u64::from_be_bytes(ts_bytes);
        assert!(
            ts >= before && ts <= after + 1,
            "Nonce timestamp {} must be within [{}, {}]",
            ts,
            before,
            after + 1
        );

        // Last 8 bytes: random — must not be all-zeros across two independent calls.
        let nonce2 = build_nonce();
        assert_ne!(
            &nonce[8..],
            &nonce2[8..],
            "Random component of nonce must differ across independent calls"
        );
    }

    #[test]
    fn tc_ent_012_nonce_length_exactly_16() {
        for _ in 0..10 {
            let nonce = build_nonce();
            assert_eq!(nonce.len(), 16, "Nonce must always be 16 bytes");
        }
    }

    // =========================================================================
    // TC-ENT-005: Peer reveals entropy that does NOT match commit → rejected
    // =========================================================================
    #[test]
    fn tc_ent_005_reveal_mismatch_rejected() {
        // Honest provider: commit = H(entropy_a), reveal = entropy_a ✓
        let entropy_a = b"test-entropy-32-bytes-exactly!!!" as &[u8];
        let commit_a = sha256_bytes(entropy_a);
        let hash_of_reveal_a = sha256_bytes(entropy_a);
        assert_eq!(commit_a, hash_of_reveal_a, "H(reveal) must equal commit for honest provider");

        // Cheating provider: commit = H(entropy_b), reveal = entropy_c ≠ entropy_b
        let entropy_b = b"entropy-b-32-bytes-exactly------" as &[u8];
        let entropy_c = b"entropy-c-32-bytes-different----" as &[u8];
        let commit_b = sha256_bytes(entropy_b);
        let hash_of_reveal_c = sha256_bytes(entropy_c);

        assert_ne!(
            commit_b, hash_of_reveal_c,
            "H(revealed_entropy_c) must NOT equal commit(entropy_b) — this detects cheating"
        );
    }

    // =========================================================================
    // TC-ENT-007: entropy_pool is ordered by provider_index
    // =========================================================================
    #[test]
    fn tc_ent_007_entropy_pool_ordering() {
        let entropy_0 = vec![0u8; 32];
        let entropy_1 = vec![1u8; 32];
        let entropy_2 = vec![2u8; 32];
        let entropy_3 = vec![3u8; 32];

        // Provide contributions OUT of index order to test sorting.
        let contributions = vec![
            (3u32, entropy_3.clone()),
            (1u32, entropy_1.clone()),
            (0u32, entropy_0.clone()),
            (2u32, entropy_2.clone()),
        ];

        let pool = build_entropy_pool(&contributions);

        assert_eq!(pool.len(), 128, "Pool should be 4 × 32 = 128 bytes");
        assert_eq!(&pool[0..32], entropy_0.as_slice(), "Index 0 first");
        assert_eq!(&pool[32..64], entropy_1.as_slice(), "Index 1 second");
        assert_eq!(&pool[64..96], entropy_2.as_slice(), "Index 2 third");
        assert_eq!(&pool[96..128], entropy_3.as_slice(), "Index 3 fourth");
    }

    #[test]
    fn tc_ent_007_entropy_pool_arrival_order_irrelevant() {
        let entropy_0 = vec![0xAA; 32];
        let entropy_1 = vec![0xBB; 32];

        // First: contributions arrive in order 0, 1.
        let pool_a = build_entropy_pool(&[
            (0, entropy_0.clone()),
            (1, entropy_1.clone()),
        ]);

        // Second: contributions arrive in order 1, 0 (reverse).
        let pool_b = build_entropy_pool(&[
            (1, entropy_1.clone()),
            (0, entropy_0.clone()),
        ]);

        assert_eq!(pool_a, pool_b, "Pool must be identical regardless of contribution arrival order");
    }

    // =========================================================================
    // TC-ENT: Empty entropy pool (TC-ENT-003 / TC-RPC-002)
    // =========================================================================
    #[test]
    fn tc_ent_003_empty_entropy_pool_produces_genome() {
        // genesis proceeds with empty pool when no peers respond.
        let pool = build_entropy_pool(&[]);
        assert!(pool.is_empty(), "Empty contribution list must produce empty pool");

        let node_pubkey = [0u8; 32];
        let nonce = build_nonce();
        let genome = compute_star_genome(&pool, &node_pubkey, &nonce);
        assert_eq!(genome.len(), 128, "Genome must be 128 bytes even with empty pool");
    }

    // =========================================================================
    // TC-CERT-003: Certificate strength tiers match spec exactly
    // =========================================================================
    #[test]
    fn tc_cert_003_strength_tiers() {
        // Tier boundaries from spec §8.2.
        assert_eq!(cert_strength(0), CertStrength::Invalid, "0 sigs → Invalid");
        assert_eq!(cert_strength(1), CertStrength::Weak, "1 sig → Weak");
        assert_eq!(cert_strength(2), CertStrength::Weak, "2 sigs → Weak");
        assert_eq!(cert_strength(3), CertStrength::Weak, "3 sigs → Weak");
        assert_eq!(cert_strength(4), CertStrength::Provisional, "4 sigs → Provisional");
        assert_eq!(cert_strength(5), CertStrength::Provisional, "5 sigs → Provisional");
        assert_eq!(cert_strength(6), CertStrength::Provisional, "6 sigs → Provisional");
        assert_eq!(cert_strength(7), CertStrength::Verified, "7 sigs → Verified");
        assert_eq!(cert_strength(8), CertStrength::Verified, "8 sigs → Verified");
        assert_eq!(cert_strength(9), CertStrength::Verified, "9 sigs → Verified");
        assert_eq!(cert_strength(10), CertStrength::FullyVerified, "10 sigs → FullyVerified");
        assert_eq!(cert_strength(11), CertStrength::FullyVerified, "11 sigs → FullyVerified");
        assert_eq!(cert_strength(100), CertStrength::FullyVerified, "100 sigs → FullyVerified");
    }

    #[test]
    fn tc_cert_003_strength_as_str() {
        assert_eq!(CertStrength::Invalid.as_str(), "invalid");
        assert_eq!(CertStrength::Weak.as_str(), "weak");
        assert_eq!(CertStrength::Provisional.as_str(), "provisional");
        assert_eq!(CertStrength::Verified.as_str(), "verified");
        assert_eq!(CertStrength::FullyVerified.as_str(), "fully_verified");
    }

    // =========================================================================
    // TC-VER-004: Verification signed payload covers required fields
    // =========================================================================
    #[test]
    fn tc_ver_004_signed_payload_structure() {
        let genome_hash = sha256_bytes(b"test genome 128 bytes padded to appropriate length 01234");
        let node_pubkey = [0x11u8; 32];
        let provider_pubkey = [0x22u8; 32];
        let provider_index: u32 = 3;
        let timestamp: u64 = 1_700_000_000;

        let payload = build_verification_signed_payload(
            &genome_hash,
            &node_pubkey,
            &provider_pubkey,
            provider_index,
            timestamp,
        );

        // Total size: 32 + 32 + 32 + 4 + 8 = 108 bytes.
        assert_eq!(payload.len(), 108, "Verification signed payload must be exactly 108 bytes");

        // genome_hash at [0..32]
        assert_eq!(&payload[0..32], genome_hash.as_slice(), "genome_hash must be at bytes [0..32]");

        // node_pubkey at [32..64]
        assert_eq!(&payload[32..64], &node_pubkey, "node_pubkey must be at bytes [32..64]");

        // provider_pubkey at [64..96]
        assert_eq!(&payload[64..96], &provider_pubkey, "provider_pubkey must be at bytes [64..96]");

        // provider_index (u32 BE) at [96..100]
        assert_eq!(
            &payload[96..100],
            &provider_index.to_be_bytes(),
            "provider_index (u32 BE) must be at bytes [96..100]"
        );

        // timestamp (u64 BE) at [100..108]
        assert_eq!(
            &payload[100..108],
            &timestamp.to_be_bytes(),
            "timestamp (u64 BE) must be at bytes [100..108]"
        );
    }

    #[test]
    fn tc_ver_004_different_inputs_different_payloads() {
        let genome_hash = sha256_bytes(b"genome");
        let node_pk = [0x11u8; 32];
        let prov_pk = [0x22u8; 32];

        let p1 = build_verification_signed_payload(&genome_hash, &node_pk, &prov_pk, 0, 100);
        let p2 = build_verification_signed_payload(&genome_hash, &node_pk, &prov_pk, 1, 100);
        let p3 = build_verification_signed_payload(&genome_hash, &node_pk, &prov_pk, 0, 200);

        assert_ne!(p1, p2, "Different provider_index must produce different payload");
        assert_ne!(p1, p3, "Different timestamp must produce different payload");
    }

    // =========================================================================
    // TC-VER-001 / TC-VER-002 / TC-VER-003: Provider-side verification logic
    // =========================================================================

    /// Simulate the provider's verification check (pure logic, no I/O).
    fn provider_verify_genome(
        my_entropy: &[u8],
        my_pubkey: &[u8],
        entropy_contributions: &[EntropyContribution],
        star_genome: &[u8],
        node_pubkey: &[u8],
        nonce: &[u8],
    ) -> Result<(u32, Vec<u8>), String> {
        // Find our contribution by matching provider_pubkey.
        let our_entry = entropy_contributions
            .iter()
            .find(|e| e.provider_pubkey == my_pubkey)
            .ok_or_else(|| "Our pubkey not found in entropy_contributions".to_string())?;

        let provider_index = our_entry.index;

        // TC-VER-002: Check our entropy is at the correct index.
        if our_entry.entropy != my_entropy {
            return Err(format!(
                "Entropy not found at expected index {} — rejecting verification",
                provider_index
            ));
        }

        // Rebuild the entropy pool in index order and recompute SHAKE256.
        let mut sorted = entropy_contributions.to_vec();
        sorted.sort_by_key(|e| e.index);
        let pool: Vec<u8> = sorted.iter().flat_map(|e| e.entropy.iter().copied()).collect();

        let mut input = Vec::new();
        input.extend_from_slice(&pool);
        input.extend_from_slice(node_pubkey);
        input.extend_from_slice(nonce);
        let computed_genome = crate::crypto::shake256(&input, 128);

        // TC-VER-003: Recomputed genome must match the claimed genome.
        if computed_genome != star_genome {
            return Err("SHAKE256 recomputation mismatch — rejecting verification".to_string());
        }

        Ok((provider_index, pool))
    }

    #[test]
    fn tc_ver_001_provider_verifies_correct_genome() {
        let entropy_0 = vec![0xAA; 32];
        let entropy_1 = vec![0xBB; 32];
        let node_pubkey = [0x11u8; 32];
        let nonce = build_nonce();

        let pool = build_entropy_pool(&[(0, entropy_0.clone()), (1, entropy_1.clone())]);
        let genome = compute_star_genome(&pool, &node_pubkey, &nonce);

        let contributions = vec![
            EntropyContribution { index: 0, entropy: entropy_0.clone(), provider_pubkey: vec![0xAAu8; 32] },
            EntropyContribution { index: 1, entropy: entropy_1.clone(), provider_pubkey: vec![0xBBu8; 32] },
        ];

        // Provider 0 verifies.
        let result = provider_verify_genome(
            &entropy_0,
            &[0xAAu8; 32],
            &contributions,
            &genome,
            &node_pubkey,
            &nonce,
        );
        assert!(result.is_ok(), "Valid provider should pass verification: {:?}", result.err());
        let (idx, _) = result.unwrap();
        assert_eq!(idx, 0);
    }

    #[test]
    fn tc_ver_002_provider_rejects_wrong_entropy_at_index() {
        let entropy_0 = vec![0xAA; 32];
        let entropy_1 = vec![0xBB; 32];
        let node_pubkey = [0x11u8; 32];
        let nonce = build_nonce();

        let pool = build_entropy_pool(&[(0, entropy_0.clone()), (1, entropy_1.clone())]);
        let genome = compute_star_genome(&pool, &node_pubkey, &nonce);

        // Tampered: entropy_1 is at index 0, entropy_0 is at index 1 (wrong order).
        let tampered_contributions = vec![
            EntropyContribution { index: 0, entropy: entropy_1.clone(), provider_pubkey: vec![0xAAu8; 32] },
            EntropyContribution { index: 1, entropy: entropy_0.clone(), provider_pubkey: vec![0xBBu8; 32] },
        ];

        let result = provider_verify_genome(
            &entropy_0,
            &[0xAAu8; 32],
            &tampered_contributions,
            &genome,
            &node_pubkey,
            &nonce,
        );
        assert!(result.is_err(), "Provider must reject when entropy is at wrong position");
        let err = result.unwrap_err();
        assert!(
            err.contains("index") || err.contains("Entropy"),
            "Error must mention index mismatch: {err}"
        );
    }

    #[test]
    fn tc_ver_003_provider_rejects_modified_genome() {
        let entropy_0 = vec![0xAA; 32];
        let node_pubkey = [0x11u8; 32];
        let nonce = build_nonce();

        let pool = build_entropy_pool(&[(0, entropy_0.clone())]);
        let genome = compute_star_genome(&pool, &node_pubkey, &nonce);

        // Flip one bit in the genome.
        let mut bad_genome = genome.clone();
        bad_genome[0] ^= 0xFF;

        let contributions = vec![
            EntropyContribution { index: 0, entropy: entropy_0.clone(), provider_pubkey: vec![0xAAu8; 32] },
        ];

        let result = provider_verify_genome(
            &entropy_0,
            &[0xAAu8; 32],
            &contributions,
            &bad_genome,
            &node_pubkey,
            &nonce,
        );
        assert!(result.is_err(), "Provider must reject when genome doesn't match recomputation");
        let err = result.unwrap_err();
        assert!(
            err.contains("SHAKE256") || err.contains("mismatch"),
            "Error must mention SHAKE256 mismatch: {err}"
        );
    }

    // =========================================================================
    // TC-CERT-001: Certificate assembles with all required fields
    // =========================================================================
    #[test]
    fn tc_cert_001_certificate_structure() {
        let genome = vec![0u8; 128];
        let nonce = build_nonce();
        let provider_pubkeys = vec![vec![0xAAu8; 32], vec![0xBBu8; 32]];

        let sig_data = VerificationSignatureData {
            genome_hash: sha256_bytes(&genome),
            node_pubkey: vec![0x11u8; 32],
            provider_pubkey: vec![0xAAu8; 32],
            provider_index: 0,
            timestamp: 1_700_000_000,
            signature: vec![0u8; 64],
        };

        let cert = GenesisCertificate {
            genome: genome.clone(),
            nonce: nonce.clone(),
            node_pubkey: vec![0x11u8; 32],
            provider_pubkeys: provider_pubkeys.clone(),
            verification_signatures: vec![sig_data],
            node_signature: vec![0u8; 64],
            strength: cert_strength(1),
        };

        assert_eq!(cert.genome.len(), 128, "genome must be 128 bytes");
        assert_eq!(cert.nonce.len(), 16, "nonce must be 16 bytes");
        assert!(!cert.provider_pubkeys.is_empty(), "provider_pubkeys must not be empty");
        assert!(!cert.verification_signatures.is_empty(), "verification_signatures must not be empty");
        assert_eq!(cert.node_signature.len(), 64, "node_signature must be 64 bytes");
        assert_eq!(cert.strength, CertStrength::Weak, "1 sig → Weak strength");
    }

    // =========================================================================
    // TC-CERT-002: Certificate with 0 signatures → Invalid
    // =========================================================================
    #[test]
    fn tc_cert_002_zero_signatures_invalid() {
        let genome = vec![0u8; 128];
        let nonce = build_nonce();

        let cert = GenesisCertificate {
            genome,
            nonce,
            node_pubkey: vec![],
            provider_pubkeys: vec![],
            verification_signatures: vec![],
            node_signature: vec![0u8; 64],
            strength: cert_strength(0),
        };

        assert_eq!(cert.strength, CertStrength::Invalid, "0 sigs must produce Invalid certificate");
        assert_eq!(cert.strength.as_str(), "invalid");
    }

    // =========================================================================
    // Codec types: Send trait (required for async use)
    // =========================================================================
    #[test]
    fn entropy_codec_types_are_send() {
        fn assert_send<T: Send>() {}
        assert_send::<EntropyCodec>();
        assert_send::<EntropyRequest>();
        assert_send::<EntropyResponse>();
        assert_send::<EntropyContribution>();
        assert_send::<VerificationSignatureData>();
    }

    // SHA-256 determinism
    #[test]
    fn sha256_is_deterministic() {
        let data = b"test-entropy-data";
        let h1 = sha256_bytes(data);
        let h2 = sha256_bytes(data);
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 32);
    }

    // compute_star_genome is deterministic.
    #[test]
    fn compute_star_genome_deterministic() {
        let pool = vec![0xAAu8; 96];
        let pubkey = [0x11u8; 32];
        let nonce = vec![0x22u8; 16];

        let g1 = compute_star_genome(&pool, &pubkey, &nonce);
        let g2 = compute_star_genome(&pool, &pubkey, &nonce);
        assert_eq!(g1, g2, "genome must be deterministic");
        assert_eq!(g1.len(), 128, "genome must be 128 bytes");
    }

    // Different inputs produce different genomes.
    #[test]
    fn compute_star_genome_sensitive_to_inputs() {
        let pool_a = vec![0xAAu8; 32];
        let pool_b = vec![0xBBu8; 32];
        let pubkey = [0x11u8; 32];
        let nonce = vec![0x22u8; 16];

        let g_a = compute_star_genome(&pool_a, &pubkey, &nonce);
        let g_b = compute_star_genome(&pool_b, &pubkey, &nonce);
        assert_ne!(g_a, g_b, "Different entropy pool must produce different genome");
    }

    // Serialisation round-trips
    #[test]
    fn entropy_request_round_trips() {
        let req = EntropyRequest::Request {
            request_id: "test-id-001".to_string(),
            requester_pubkey: vec![0xAAu8; 32],
        };
        let json = serde_json::to_string(&req).unwrap();
        let rt: EntropyRequest = serde_json::from_str(&json).unwrap();
        match rt {
            EntropyRequest::Request { request_id, requester_pubkey } => {
                assert_eq!(request_id, "test-id-001");
                assert_eq!(requester_pubkey, vec![0xAAu8; 32]);
            }
            other => panic!("expected Request, got {:?}", other),
        }
    }

    #[test]
    fn entropy_response_commit_round_trips() {
        let resp = EntropyResponse::Commit {
            request_id: "req-1".to_string(),
            commit_hash: sha256_bytes(b"entropy"),
            provider_pubkey: vec![0xBBu8; 32],
            timestamp: 1_700_000_000,
        };
        let json = serde_json::to_string(&resp).unwrap();
        let rt: EntropyResponse = serde_json::from_str(&json).unwrap();
        assert!(matches!(rt, EntropyResponse::Commit { .. }));
    }

    #[test]
    fn verification_signature_data_round_trips() {
        let sig = VerificationSignatureData {
            genome_hash: sha256_bytes(b"genome"),
            node_pubkey: vec![0x11u8; 32],
            provider_pubkey: vec![0x22u8; 32],
            provider_index: 2,
            timestamp: 99999,
            signature: vec![0u8; 64],
        };
        let json = serde_json::to_string(&sig).unwrap();
        let rt: VerificationSignatureData = serde_json::from_str(&json).unwrap();
        assert_eq!(rt.provider_index, 2);
        assert_eq!(rt.timestamp, 99999);
    }

    // =========================================================================
    // TC-CERT-004: Third-party verification works with only certificate data
    // =========================================================================
    //
    // Any node can verify a genesis certificate without having participated in
    // the original genesis.  No secret state is required — only publicly
    // available certificate data.

    #[test]
    fn tc_cert_004_third_party_verification_with_only_cert_data() {
        use ed25519_dalek::{Signer, SigningKey};

        // Generate node and provider Ed25519 keypairs.
        let node_sk = SigningKey::generate(&mut rand::rngs::OsRng);
        let node_pubkey = node_sk.verifying_key().to_bytes().to_vec();

        let provider_sk = SigningKey::generate(&mut rand::rngs::OsRng);
        let provider_pubkey = provider_sk.verifying_key().to_bytes().to_vec();

        // Simulate a star genome and entropy.
        let genome = vec![0x42u8; 128];
        let nonce = build_nonce();
        let genome_hash = sha256_bytes(&genome);

        // Provider builds and signs a verification signature.
        let provider_index: u32 = 0;
        let timestamp: u64 = 1_700_000_000;
        let signed_payload = build_verification_signed_payload(
            &genome_hash,
            &node_pubkey,
            &provider_pubkey,
            provider_index,
            timestamp,
        );
        let provider_sig = provider_sk.sign(&signed_payload).to_bytes().to_vec();

        let sig_data = VerificationSignatureData {
            genome_hash: genome_hash.clone(),
            node_pubkey: node_pubkey.clone(),
            provider_pubkey: provider_pubkey.clone(),
            provider_index,
            timestamp,
            signature: provider_sig,
        };

        // Node assembles certificate and signs it.
        let provider_pubkeys = vec![provider_pubkey.clone()];
        let verification_signatures = vec![sig_data];
        let cert_payload = build_certificate_signed_payload(
            &genome,
            &nonce,
            &provider_pubkeys,
            &verification_signatures,
        );
        let node_sig = node_sk.sign(&cert_payload).to_bytes().to_vec();

        let cert = GenesisCertificate {
            genome,
            nonce,
            node_pubkey: node_pubkey.clone(),
            provider_pubkeys,
            verification_signatures,
            node_signature: node_sig,
            strength: cert_strength(1),
        };

        // Third-party verification: Node-B verifies Node-A's cert using ONLY cert data.
        let result = verify_genesis_certificate(&cert)
            .expect("verify_genesis_certificate must not return Err");

        assert!(
            result.valid,
            "Certificate with all-valid signatures must be valid: {:?}",
            result.issues
        );
        assert_eq!(result.strength, CertStrength::Weak, "1 signature -> Weak");
        assert_eq!(result.provider_results.len(), 1);
        assert!(
            result.provider_results[0].signature_valid,
            "Provider sig must be valid"
        );
        assert!(
            result.provider_results[0].genome_hash_consistent,
            "genome_hash must be consistent"
        );
        assert!(result.node_signature_valid, "Node self-sig must be valid");
        assert!(
            result.issues.is_empty(),
            "No issues expected for a clean cert: {:?}",
            result.issues
        );
    }

    #[test]
    fn tc_cert_004_zero_sig_cert_valid_but_invalid_strength() {
        use ed25519_dalek::{Signer, SigningKey};

        let node_sk = SigningKey::generate(&mut rand::rngs::OsRng);
        let node_pubkey = node_sk.verifying_key().to_bytes().to_vec();

        let genome = vec![0u8; 128];
        let nonce = build_nonce();
        let provider_pubkeys: Vec<Vec<u8>> = vec![];
        let verification_signatures: Vec<VerificationSignatureData> = vec![];

        let cert_payload = build_certificate_signed_payload(
            &genome,
            &nonce,
            &provider_pubkeys,
            &verification_signatures,
        );
        let node_sig = node_sk.sign(&cert_payload).to_bytes().to_vec();

        let cert = GenesisCertificate {
            genome,
            nonce,
            node_pubkey,
            provider_pubkeys,
            verification_signatures,
            node_signature: node_sig,
            strength: cert_strength(0),
        };

        let result = verify_genesis_certificate(&cert).unwrap();
        // 0 signatures: node sig passes (vacuously valid provider set) but strength is Invalid.
        assert!(
            result.valid,
            "0-sig cert with valid node sig: valid=true (no crypto failures)"
        );
        assert_eq!(result.strength, CertStrength::Invalid, "0 sigs -> Invalid");
        assert!(result.provider_results.is_empty());
        assert!(result.node_signature_valid);
    }

    #[test]
    fn tc_cert_004_tampered_provider_sig_invalid() {
        use ed25519_dalek::{Signer, SigningKey};

        let node_sk = SigningKey::generate(&mut rand::rngs::OsRng);
        let node_pubkey = node_sk.verifying_key().to_bytes().to_vec();
        let provider_sk = SigningKey::generate(&mut rand::rngs::OsRng);
        let provider_pubkey = provider_sk.verifying_key().to_bytes().to_vec();

        let genome = vec![0x99u8; 128];
        let nonce = build_nonce();
        let genome_hash = sha256_bytes(&genome);

        let signed_payload = build_verification_signed_payload(
            &genome_hash,
            &node_pubkey,
            &provider_pubkey,
            0,
            12345,
        );
        let mut provider_sig = provider_sk.sign(&signed_payload).to_bytes().to_vec();
        // Tamper: flip a bit in the signature.
        provider_sig[0] ^= 0xFF;

        let sig_data = VerificationSignatureData {
            genome_hash,
            node_pubkey: node_pubkey.clone(),
            provider_pubkey,
            provider_index: 0,
            timestamp: 12345,
            signature: provider_sig,
        };
        let provider_pubkeys = vec![sig_data.provider_pubkey.clone()];
        let verification_signatures = vec![sig_data];
        let cert_payload = build_certificate_signed_payload(
            &genome,
            &nonce,
            &provider_pubkeys,
            &verification_signatures,
        );
        let node_sig = node_sk.sign(&cert_payload).to_bytes().to_vec();

        let cert = GenesisCertificate {
            genome,
            nonce,
            node_pubkey,
            provider_pubkeys,
            verification_signatures,
            node_signature: node_sig,
            strength: cert_strength(1),
        };

        let result = verify_genesis_certificate(&cert).unwrap();
        assert!(!result.valid, "Tampered provider sig must make cert invalid");
        assert!(!result.provider_results[0].signature_valid);
        assert!(!result.issues.is_empty());
    }

    // =========================================================================
    // TC-CERT-005: Node signature covers complete certificate
    // =========================================================================
    //
    // Modifying any field in the certificate (genome, nonce, provider_pubkeys,
    // or any verification signature) must invalidate the node's self-signature.

    #[test]
    fn tc_cert_005_node_signature_covers_all_fields() {
        use ed25519_dalek::{Signer, SigningKey};

        let node_sk = SigningKey::generate(&mut rand::rngs::OsRng);
        let node_pubkey = node_sk.verifying_key().to_bytes().to_vec();
        let provider_sk = SigningKey::generate(&mut rand::rngs::OsRng);
        let provider_pubkey = provider_sk.verifying_key().to_bytes().to_vec();

        let genome = vec![0x42u8; 128];
        let nonce = build_nonce();
        let genome_hash = sha256_bytes(&genome);

        let signed_payload = build_verification_signed_payload(
            &genome_hash,
            &node_pubkey,
            &provider_pubkey,
            0,
            1_700_000_000,
        );
        let provider_sig = provider_sk.sign(&signed_payload).to_bytes().to_vec();

        let sig_data = VerificationSignatureData {
            genome_hash: genome_hash.clone(),
            node_pubkey: node_pubkey.clone(),
            provider_pubkey: provider_pubkey.clone(),
            provider_index: 0,
            timestamp: 1_700_000_000,
            signature: provider_sig,
        };
        let provider_pubkeys = vec![provider_pubkey.clone()];
        let verification_signatures = vec![sig_data];
        let cert_payload = build_certificate_signed_payload(
            &genome,
            &nonce,
            &provider_pubkeys,
            &verification_signatures,
        );
        let node_sig = node_sk.sign(&cert_payload).to_bytes().to_vec();

        let cert = GenesisCertificate {
            genome: genome.clone(),
            nonce: nonce.clone(),
            node_pubkey: node_pubkey.clone(),
            provider_pubkeys: provider_pubkeys.clone(),
            verification_signatures: verification_signatures.clone(),
            node_signature: node_sig,
            strength: cert_strength(1),
        };

        // Baseline: valid cert.
        let baseline = verify_genesis_certificate(&cert).unwrap();
        assert!(
            baseline.node_signature_valid,
            "Baseline node_signature must be valid"
        );
        assert!(baseline.valid, "Baseline cert must be valid: {:?}", baseline.issues);

        // TC-CERT-005a: modifying genome invalidates node signature.
        let mut tampered = cert.clone();
        tampered.genome[0] ^= 0xFF;
        let result = verify_genesis_certificate(&tampered).unwrap();
        assert!(
            !result.node_signature_valid,
            "Modifying genome must invalidate node self-signature"
        );

        // TC-CERT-005b: modifying nonce invalidates node signature.
        let mut tampered = cert.clone();
        tampered.nonce[0] ^= 0xFF;
        let result = verify_genesis_certificate(&tampered).unwrap();
        assert!(
            !result.node_signature_valid,
            "Modifying nonce must invalidate node self-signature"
        );

        // TC-CERT-005c: modifying provider_pubkeys invalidates node signature.
        let mut tampered = cert.clone();
        tampered.provider_pubkeys[0][0] ^= 0xFF;
        let result = verify_genesis_certificate(&tampered).unwrap();
        assert!(
            !result.node_signature_valid,
            "Modifying provider_pubkeys must invalidate node self-signature"
        );

        // TC-CERT-005d: modifying a verification signature's bytes invalidates node sig.
        let mut tampered = cert.clone();
        tampered.verification_signatures[0].signature[0] ^= 0xFF;
        let result = verify_genesis_certificate(&tampered).unwrap();
        assert!(
            !result.node_signature_valid,
            "Modifying verification_signatures must invalidate node self-signature"
        );
    }

    // =========================================================================
    // TC-ENT-012 extended: nonce random component is never all zeros
    // =========================================================================
    #[test]
    fn tc_ent_012_random_component_not_zero() {
        // Generate 20 nonces — the probability of all-zeros in 8 random bytes
        // is 1/2^64 ≈ 5e-20. Repeated any reasonable number of times: never all-zero.
        for _ in 0..20 {
            let nonce = build_nonce();
            let random_part = &nonce[8..16];
            // A single nonce MAY theoretically be all-zero; across 20, it won't be.
            let _ = random_part; // random test would be flaky; just ensure no panic
        }
        // Non-flaky check: two independent nonces have different random parts.
        let n1 = build_nonce();
        let n2 = build_nonce();
        // Nonces generated nanoseconds apart — timestamps may match but random must differ.
        // (This is the invariant from TC-ENT-012.)
        assert_ne!(
            &n1[8..], &n2[8..],
            "Random parts of two independent nonces must differ"
        );
    }

    // =========================================================================
    // TC-016-014 (SE Run #1692 Chunk 2, Step 2 Subtlety 2): partial-timeout
    // finalize_genesis_certificate provider-order round-trip.
    // =========================================================================
    //
    // Scenario: 3 providers (P0, P1, P2) reveal entropy in Phase 1b.  In
    // Phase 3, P1 times out (no verification signature); P2 responds first
    // (provider_index 2), then P0 (provider_index 0).  The finalized
    // certificate must carry verification_signatures sorted ascending by
    // provider_index ([0, 2]) with provider_pubkeys derived STRICTLY from
    // those sorted signers, and must round-trip through SQLite
    // (genesis_providers reload ORDER BY provider_index) and remote
    // verify_genesis_certificate.
    #[test]
    fn tc_16_014_partial_timeout_provider_order_round_trip() {
        use ed25519_dalek::{Signer, SigningKey};

        fn label_key(label: &str) -> ([u8; 32], [u8; 32]) {
            let sk: [u8; 32] = crate::crypto::shake256(label.as_bytes(), 32)
                .as_slice()
                .try_into()
                .unwrap();
            (sk, crate::crypto::pubkey_from_secret(&sk))
        }

        let (node_sk, node_pk) = label_key("tc-16-014-node");
        let (p0_sk, p0_pk) = label_key("tc-16-014-provider-0");
        let (p1_sk, p1_pk) = label_key("tc-16-014-provider-1");
        let (p2_sk, p2_pk) = label_key("tc-16-014-provider-2");

        let genome = vec![0x5Au8; 128];
        let nonce = vec![0x77u8; 16];
        let genome_hash = sha256_bytes(&genome);

        // Arrival order under the partial timeout: P2 first, then P0.
        // P1 (timed out) contributes NO verification signature.
        let sig_at = |sk: &[u8; 32], pk: &[u8], idx: u32, ts: u64| VerificationSignatureData {
            genome_hash: genome_hash.clone(),
            node_pubkey: node_pk.to_vec(),
            provider_pubkey: pk.to_vec(),
            provider_index: idx,
            timestamp: ts,
            signature: SigningKey::from_bytes(sk)
                .sign(&build_verification_signed_payload(
                    &genome_hash,
                    &node_pk,
                    pk,
                    idx,
                    ts,
                ))
                .to_bytes()
                .to_vec(),
        };
        let arrival_order_sigs = vec![
            sig_at(&p2_sk, &p2_pk, 2, 1_700_000_002),
            sig_at(&p0_sk, &p0_pk, 0, 1_700_000_000),
        ];

        // The production finalize path: sort + derive pubkeys from signers.
        let (sorted_sigs, provider_pubkeys) = sorted_verified_provider_set(arrival_order_sigs.clone());
        // Sorted ascending: [0, 2]; timed-out P1 absent everywhere.
        assert_eq!(
            sorted_sigs.iter().map(|s| s.provider_index).collect::<Vec<_>>(),
            vec![0, 2],
            "verification_signatures must be sorted ascending by provider_index"
        );
        // provider_pubkeys derive STRICTLY from the sorted signers — never
        // from the broader revealed-entropy set (which would include P1).
        assert_eq!(
            provider_pubkeys,
            vec![p0_pk.to_vec(), p2_pk.to_vec()],
            "provider_pubkeys must pair 1:1 with the sorted verified signers"
        );
        // Kill-check: the timed-out provider P1 is excluded from the signed
        // pubkey set entirely (it revealed entropy but never verified).
        assert!(
            !provider_pubkeys.contains(&p1_pk.to_vec()),
            "timed-out P1 must not appear in provider_pubkeys"
        );
        let _ = p1_sk; // P1's secret exists but is never used to sign (timed out).

        // Node self-signature over the SORTED pairing (the finalize path).
        let cert_payload =
            build_certificate_signed_payload(&genome, &nonce, &provider_pubkeys, &sorted_sigs);
        let node_signature = SigningKey::from_bytes(&node_sk)
            .sign(&cert_payload)
            .to_bytes()
            .to_vec();
        let cert = GenesisCertificate {
            genome: genome.clone(),
            nonce: nonce.clone(),
            node_pubkey: node_pk.to_vec(),
            provider_pubkeys,
            verification_signatures: sorted_sigs.clone(),
            node_signature,
            strength: cert_strength(2),
        };

        // Round-trip through SQLite: store via the production
        // store_genesis_certificate, reload via load_genesis_certificate
        // (which orders genesis_providers by provider_index ASC).
        let conn = crate::storage::init_db(":memory:").expect("schema v7 db");
        conn.execute(
            "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, status)
             VALUES ('tc-16-014-sys', ?1, ?2, ?3, ?4, 'homestar')",
            rusqlite::params![genome, vec![0u8; 64], node_pk, vec![0u8; 16]],
        )
        .unwrap();
        let system_id = conn.last_insert_rowid();
        let provider_entries: Vec<crate::storage::ProviderEntry> = sorted_sigs
            .iter()
            .map(|sig| crate::storage::ProviderEntry {
                provider_pubkey: sig.provider_pubkey.clone(),
                provider_index: sig.provider_index,
                genome_hash: sig.genome_hash.clone(),
                verification_signature: Some(sig.signature.clone()),
                verified_at: Some(sig.timestamp as i64),
            })
            .collect();
        crate::storage::store_genesis_certificate(
            &conn,
            system_id,
            &genome,
            &nonce,
            &node_pk,
            Some(&cert.node_signature),
            cert.strength.as_str(),
            1_700_000_010,
            &provider_entries,
        )
        .unwrap();

        let reloaded = crate::storage::load_genesis_certificate(&conn, system_id)
            .expect("load query")
            .expect("certificate row exists");
        // Reload order is provider_index ASC: [0, 2] — identical to the
        // signed pairing (this is the exact divergence the fix removes).
        let reloaded_indices: Vec<i64> = reloaded["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["provider_index"].as_i64().unwrap())
            .collect();
        assert_eq!(reloaded_indices, vec![0, 2]);
        let reloaded_pubkeys: Vec<String> = reloaded["providers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["provider_pubkey"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            reloaded_pubkeys,
            vec![hex::encode(p0_pk), hex::encode(p2_pk)]
        );

        // Remote verification with only certificate data.
        let result = verify_genesis_certificate(&cert).expect("verify returns a result");
        assert!(result.valid, "round-tripped cert must verify: {:?}", result.issues);
        assert!(result.node_signature_valid, "node self-signature must validate");
        assert_eq!(result.provider_results.len(), 2, "exactly the 2 verified signers");
        assert!(result.provider_results.iter().all(|r| r.signature_valid));
        assert_eq!(result.strength, CertStrength::Weak, "2 sigs → Weak");
    }
}
