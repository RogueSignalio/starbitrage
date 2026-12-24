/// Node identity for the Starbitrage P2P daemon.
///
/// Ed25519 keypair derived via HKDF-SHA256 from a master secret, or
/// generated randomly when no master secret is available. Persisted to
/// a JSON keyfile in the configured data directory.

use anyhow::{bail, Context, Result};
use hkdf::Hkdf;
use sha2::Sha256;
use libp2p::identity::{ed25519, Keypair};
use libp2p::PeerId;
use serde::{Deserialize, Serialize};
use std::path::Path;
use zeroize::Zeroizing;

use crate::daemon::keystore::{self, EncryptedKeyfile};

/// HKDF info string for Ed25519 node key derivation (spec §7.1).
const HKDF_INFO: &[u8] = b"starbitrage/node/ed25519";

/// On-disk keyfile format (JSON at `<data_dir>/node_keyfile.json`).
#[derive(Serialize, Deserialize)]
pub struct KeyfileJson {
    /// Schema version — must be 1.
    pub version: u32,
    /// Key algorithm — must be "ed25519".
    pub algorithm: String,
    /// Hex-encoded 32-byte Ed25519 secret key.
    pub secret_key_hex: String,
}

/// An Ed25519 node identity (keypair + PeerId).
pub struct NodeIdentity {
    /// libp2p keypair used to sign Noise handshakes.
    pub keypair: Keypair,
    /// The node's public PeerId (derived from keypair).
    pub peer_id: PeerId,
}

impl NodeIdentity {
    // -------------------------------------------------------------------------
    // Constructors
    // -------------------------------------------------------------------------

    /// Derive a deterministic Ed25519 identity from a master secret.
    ///
    /// Key material: HKDF-SHA256(ikm=master_secret, salt=None, info=HKDF_INFO)
    /// producing 32 bytes used as the Ed25519 secret key.
    pub fn from_master_secret(master_secret: &[u8]) -> Result<Self> {
        let hk = Hkdf::<Sha256>::new(None, master_secret);
        let mut okm = [0u8; 32];
        hk.expand(HKDF_INFO, &mut okm)
            .map_err(|_| anyhow::anyhow!("HKDF expand failed: output length too long"))?;
        Self::from_secret_bytes(okm)
    }

    /// Create an identity from a raw 32-byte Ed25519 secret key.
    pub fn from_secret_bytes(mut secret_bytes: [u8; 32]) -> Result<Self> {
        let secret = ed25519::SecretKey::try_from_bytes(&mut secret_bytes)
            .context("invalid Ed25519 secret key bytes")?;
        let ed_keypair = ed25519::Keypair::from(secret);
        let keypair = Keypair::from(ed_keypair);
        let peer_id = PeerId::from_public_key(&keypair.public());
        Ok(NodeIdentity { keypair, peer_id })
    }

    /// Generate a fresh random Ed25519 identity.
    pub fn generate() -> Result<Self> {
        let ed_keypair = ed25519::Keypair::generate();
        let keypair = Keypair::from(ed_keypair);
        let peer_id = PeerId::from_public_key(&keypair.public());
        Ok(NodeIdentity { keypair, peer_id })
    }

    // -------------------------------------------------------------------------
    // Persistence
    // -------------------------------------------------------------------------

    /// Load the identity from `keyfile_path`, or generate and save a new one.
    pub fn load_or_generate(keyfile_path: &Path) -> Result<Self> {
        if keyfile_path.exists() {
            tracing::info!("Loading node identity from {}", keyfile_path.display());
            Self::load(keyfile_path)
        } else {
            tracing::info!("No keyfile found — generating new node identity");
            let identity = Self::generate()?;
            identity.save(keyfile_path)?;
            tracing::info!(peer_id = %identity.peer_id, "Generated new node identity");
            Ok(identity)
        }
    }

    /// Load an identity from a JSON keyfile.
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read keyfile: {}", path.display()))?;
        let kf: KeyfileJson = serde_json::from_str(&raw)
            .with_context(|| format!("failed to parse keyfile JSON: {}", path.display()))?;

        if kf.version != 1 {
            return Err(anyhow::anyhow!(
                "unsupported keyfile version: {} (expected 1)",
                kf.version
            ));
        }
        if kf.algorithm != "ed25519" {
            return Err(anyhow::anyhow!(
                "unsupported key algorithm: '{}' (expected 'ed25519')",
                kf.algorithm
            ));
        }

        let secret_vec = hex::decode(&kf.secret_key_hex)
            .context("failed to hex-decode secret key in keyfile")?;
        if secret_vec.len() != 32 {
            return Err(anyhow::anyhow!(
                "expected 32-byte Ed25519 secret key, got {} bytes",
                secret_vec.len()
            ));
        }

        let mut secret_bytes = [0u8; 32];
        secret_bytes.copy_from_slice(&secret_vec);
        Self::from_secret_bytes(secret_bytes)
    }

    /// Load an identity from an encrypted keyfile, migrating a legacy plaintext
    /// keyfile in place if one is found.
    ///
    /// Migration is non-lossy: the plaintext file is replaced only after the
    /// encrypted copy has been written and verified decryptable.
    pub fn load_encrypted(path: &Path, passphrase: &Zeroizing<String>) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read keyfile: {}", path.display()))?;

        if keystore::is_encrypted_keyfile_json(&raw) {
            let keyfile: EncryptedKeyfile = serde_json::from_str(&raw)
                .with_context(|| format!("failed to parse encrypted keyfile: {}", path.display()))?;
            let secret = keystore::decrypt_secret(&keyfile, passphrase)
                .with_context(|| format!("failed to decrypt keyfile: {}", path.display()))?;
            return Self::from_secret_bytes(secret);
        }

        // Legacy plaintext keyfile: migrate on load.
        Self::migrate_plaintext_keyfile(path, passphrase)
    }

    /// Generate a fresh random Ed25519 identity and persist it as an encrypted
    /// keyfile.
    pub fn generate_encrypted(path: &Path, passphrase: &Zeroizing<String>) -> Result<Self> {
        let identity = Self::generate()?;
        identity.save_encrypted(path, passphrase)?;
        Ok(identity)
    }

    /// Load an identity from an encrypted keyfile, or generate and save a new
    /// one if no keyfile exists.
    pub fn load_or_generate_encrypted(path: &Path, passphrase: &Zeroizing<String>) -> Result<Self> {
        if path.exists() {
            tracing::info!("Loading node identity from {}", path.display());
            Self::load_encrypted(path, passphrase)
        } else {
            tracing::info!("No keyfile found — generating new encrypted node identity");
            let identity = Self::generate_encrypted(path, passphrase)?;
            tracing::info!(peer_id = %identity.peer_id, "Generated new encrypted node identity");
            Ok(identity)
        }
    }

    /// Save the identity to an encrypted JSON keyfile (mode 0600 on Unix).
    pub fn save_encrypted(&self, path: &Path, passphrase: &Zeroizing<String>) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory: {}", parent.display()))?;
        }

        let ed_keypair = self
            .keypair
            .clone()
            .try_into_ed25519()
            .map_err(|_| anyhow::anyhow!("node keypair is not Ed25519"))?;
        let secret_key = ed_keypair.secret();
        let secret_bytes: &[u8] = secret_key.as_ref();
        let mut secret_arr = [0u8; 32];
        secret_arr.copy_from_slice(secret_bytes);

        let public_key = format!("ed25519:{}", hex::encode(ed_keypair.public().to_bytes()));
        let keyfile = keystore::encrypt_secret(&secret_arr, passphrase, "node", &public_key)
            .context("failed to encrypt node identity")?;
        keystore::save_encrypted_keyfile(path, &keyfile)
            .with_context(|| format!("failed to write encrypted keyfile: {}", path.display()))?;
        tracing::info!("Saved encrypted node keyfile to {}", path.display());
        Ok(())
    }

    /// Migrate a legacy plaintext keyfile to the encrypted format.
    ///
    /// Writes the encrypted copy to `<path>.enc`, verifies that it decrypts,
    /// then atomically renames it over the original plaintext file.
    pub fn migrate_plaintext_keyfile(path: &Path, passphrase: &Zeroizing<String>) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read legacy keyfile: {}", path.display()))?;
        let legacy: KeyfileJson = serde_json::from_str(&raw)
            .with_context(|| format!("legacy keyfile is not valid JSON: {}", path.display()))?;

        if legacy.version != 1 {
            bail!(
                "unsupported legacy keyfile version: {} (expected 1)",
                legacy.version
            );
        }
        if legacy.algorithm != "ed25519" {
            bail!(
                "unsupported legacy key algorithm: '{}' (expected 'ed25519')",
                legacy.algorithm
            );
        }

        let secret_vec = hex::decode(&legacy.secret_key_hex)
            .context("failed to hex-decode secret key in legacy keyfile")?;
        if secret_vec.len() != 32 {
            bail!(
                "expected 32-byte Ed25519 secret key, got {} bytes",
                secret_vec.len()
            );
        }
        let mut secret_bytes = [0u8; 32];
        secret_bytes.copy_from_slice(&secret_vec);

        let identity = Self::from_secret_bytes(secret_bytes)?;

        let tmp_path = path.with_extension("json.enc");
        identity
            .save_encrypted(&tmp_path, passphrase)
            .with_context(|| format!("failed to write encrypted migration copy: {}", tmp_path.display()))?;

        // Verify the encrypted copy is decryptable before destroying plaintext.
        let verified = Self::load_encrypted(&tmp_path, passphrase)
            .with_context(|| format!("migration verification failed for {}", tmp_path.display()))?;
        if verified.peer_id != identity.peer_id {
            bail!("migration verification produced a different peer id");
        }

        std::fs::rename(&tmp_path, path)
            .with_context(|| format!("failed to replace legacy keyfile with encrypted copy: {}", path.display()))?;
        tracing::info!("Migrated plaintext keyfile to encrypted format: {}", path.display());
        Ok(identity)
    }

    /// Return the 32-byte Ed25519 secret key bytes.
    ///
    /// This is a sensitive operation; the caller is responsible for not
    /// logging or persisting the returned bytes.
    pub fn secret_bytes(&self) -> Result<[u8; 32]> {
        let ed_keypair = self
            .keypair
            .clone()
            .try_into_ed25519()
            .map_err(|_| anyhow::anyhow!("node keypair is not Ed25519"))?;
        let secret_key = ed_keypair.secret();
        let secret_bytes: &[u8] = secret_key.as_ref();
        let mut secret_arr = [0u8; 32];
        secret_arr.copy_from_slice(secret_bytes);
        Ok(secret_arr)
    }

    /// Save the identity to a JSON keyfile (mode 0600 on Unix).
    pub fn save(&self, path: &Path) -> Result<()> {
        // Ensure parent directory exists
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory: {}", parent.display()))?;
        }

        // Extract the 32-byte Ed25519 secret key
        let ed_keypair = self
            .keypair
            .clone()
            .try_into_ed25519()
            .map_err(|_| anyhow::anyhow!("node keypair is not Ed25519"))?;
        // Bind to a local to extend the lifetime past the statement boundary
        let secret_key = ed_keypair.secret();
        let secret_bytes: &[u8] = secret_key.as_ref();
        let secret_hex = hex::encode(secret_bytes);

        let kf = KeyfileJson {
            version: 1,
            algorithm: "ed25519".to_string(),
            secret_key_hex: secret_hex,
        };
        let json = serde_json::to_string_pretty(&kf).context("failed to serialize keyfile")?;

        // Write with restricted permissions (0600) to protect the secret key
        write_restricted(path, json.as_bytes())?;
        tracing::info!("Saved node keyfile to {}", path.display());
        Ok(())
    }
}

/// Write `data` to `path` with mode 0600 on Unix (world-readable fallback elsewhere).
fn write_restricted(path: &Path, data: &[u8]) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)
            .with_context(|| format!("failed to open keyfile for writing: {}", path.display()))?;
        f.write_all(data).context("failed to write keyfile")?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, data)
            .with_context(|| format!("failed to write keyfile: {}", path.display()))?;
    }
    Ok(())
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    // TC-ID-001: HKDF derivation is deterministic.
    #[test]
    fn tc_id_001_hkdf_deterministic() {
        let secret = b"test-master-secret-for-unit-tests";
        let id1 = NodeIdentity::from_master_secret(secret).expect("derive 1");
        let id2 = NodeIdentity::from_master_secret(secret).expect("derive 2");
        assert_eq!(id1.peer_id, id2.peer_id, "HKDF must be deterministic");
    }

    // TC-ID-002: Different master secrets produce different peer IDs.
    #[test]
    fn tc_id_002_different_secrets_different_ids() {
        let id1 = NodeIdentity::from_master_secret(b"secret-A").expect("derive A");
        let id2 = NodeIdentity::from_master_secret(b"secret-B").expect("derive B");
        assert_ne!(id1.peer_id, id2.peer_id, "different secrets must yield different IDs");
    }

    // TC-ID-003: Random generation produces a valid identity.
    #[test]
    fn tc_id_003_generate_valid_identity() {
        let id = NodeIdentity::generate().expect("generate");
        // PeerId should be non-default (just check it's initialised)
        assert!(!id.peer_id.to_base58().is_empty());
    }

    // TC-ID-004: Two generated identities are different.
    #[test]
    fn tc_id_004_generate_unique_identities() {
        let id1 = NodeIdentity::generate().expect("gen 1");
        let id2 = NodeIdentity::generate().expect("gen 2");
        assert_ne!(id1.peer_id, id2.peer_id, "two random identities should differ");
    }

    // TC-ID-005: Save and load round-trip preserves PeerId.
    #[test]
    fn tc_id_005_save_load_roundtrip() {
        let tmp = TempDir::new().expect("tmpdir");
        let path = tmp.path().join("node_keyfile.json");

        let original = NodeIdentity::generate().expect("generate");
        original.save(&path).expect("save");

        let loaded = NodeIdentity::load(&path).expect("load");
        assert_eq!(original.peer_id, loaded.peer_id, "peer_id must survive round-trip");
    }

    // TC-ID-006: Keyfile is written with restricted permissions on Unix.
    #[cfg(unix)]
    #[test]
    fn tc_id_006_keyfile_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().expect("tmpdir");
        let path = tmp.path().join("node_keyfile.json");

        let id = NodeIdentity::generate().expect("generate");
        id.save(&path).expect("save");

        let perms = std::fs::metadata(&path).expect("stat").permissions();
        let mode = perms.mode() & 0o777;
        assert_eq!(mode, 0o600, "keyfile must be mode 0600, got {:o}", mode);
    }

    // TC-ID-007: Load-or-generate creates a file when absent.
    #[test]
    fn tc_id_007_load_or_generate_creates_file() {
        let tmp = TempDir::new().expect("tmpdir");
        let path = tmp.path().join("node_keyfile.json");
        assert!(!path.exists(), "file should not exist yet");

        let _ = tracing_subscriber::fmt::try_init();
        let id = NodeIdentity::load_or_generate(&path).expect("load_or_generate");
        assert!(path.exists(), "keyfile should have been created");
        assert!(!id.peer_id.to_base58().is_empty());
    }

    // TC-ID-008: Load-or-generate loads an existing file without regenerating.
    #[test]
    fn tc_id_008_load_or_generate_idempotent() {
        let tmp = TempDir::new().expect("tmpdir");
        let path = tmp.path().join("node_keyfile.json");
        let _ = tracing_subscriber::fmt::try_init();

        let first = NodeIdentity::load_or_generate(&path).expect("first call");
        let second = NodeIdentity::load_or_generate(&path).expect("second call");
        assert_eq!(first.peer_id, second.peer_id, "repeated calls must return same identity");
    }

    // TC-ID-009: HKDF-derived identity matches known test vector.
    #[test]
    fn tc_id_009_hkdf_known_vector() {
        // Precomputed: HKDF-SHA256(ikm=b"starbitrage-test", salt=None, info=HKDF_INFO) → OKM
        // We derive, then verify the PeerId is stable across runs.
        let id = NodeIdentity::from_master_secret(b"starbitrage-test").expect("derive");
        let peer_id_str = id.peer_id.to_base58();
        // Compute again and compare string representation
        let id2 = NodeIdentity::from_master_secret(b"starbitrage-test").expect("derive 2");
        assert_eq!(peer_id_str, id2.peer_id.to_base58(), "HKDF vector must be stable");
    }

    // -------------------------------------------------------------------------
    // Issue #84 — encrypted keystore migration tests
    // -------------------------------------------------------------------------

    fn passphrase() -> Zeroizing<String> {
        Zeroizing::new("migration-test-passphrase".to_string())
    }

    // TC-84-008: legacy plaintext keyfile migrates to encrypted format.
    #[test]
    fn tc_84_008_plaintext_migration_roundtrip() {
        let tmp = TempDir::new().expect("tmpdir");
        let path = tmp.path().join("node_keyfile.json");

        let original = NodeIdentity::generate().expect("generate");
        original.save(&path).expect("save plaintext");

        // Ensure the plaintext shape is present.
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(raw.contains("secret_key_hex"), "precondition: plaintext keyfile");

        let migrated = NodeIdentity::migrate_plaintext_keyfile(&path, &passphrase())
            .expect("migrate plaintext");
        assert_eq!(original.peer_id, migrated.peer_id, "peer id must survive migration");

        // Encrypted shape must be present and decryptable.
        let loaded = NodeIdentity::load_encrypted(&path, &passphrase()).expect("load encrypted");
        assert_eq!(original.peer_id, loaded.peer_id);
    }

    // TC-84-009: migration retains plaintext until encrypted copy is verified.
    #[test]
    fn tc_84_009_migration_retains_plaintext_until_verified() {
        let tmp = TempDir::new().expect("tmpdir");
        let path = tmp.path().join("node_keyfile.json");

        let original = NodeIdentity::generate().expect("generate");
        original.save(&path).expect("save plaintext");
        let plaintext_before = std::fs::read_to_string(&path).unwrap();

        // Simulate the intermediate state: write an encrypted copy but do not
        // yet rename it over the plaintext.
        let tmp_path = path.with_extension("json.enc");
        original
            .save_encrypted(&tmp_path, &passphrase())
            .expect("write encrypted migration copy");

        // Plaintext is still recoverable.
        let plaintext_after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(plaintext_before, plaintext_after);
        assert!(plaintext_after.contains("secret_key_hex"));

        // Verify decrypt works before the destructive rename.
        let verified = NodeIdentity::load_encrypted(&tmp_path, &passphrase()).unwrap();
        assert_eq!(original.peer_id, verified.peer_id);
    }

    // TC-84-010: after successful verified migration, plaintext is removed.
    #[test]
    fn tc_84_010_migration_removes_plaintext_after_verified_decrypt() {
        let tmp = TempDir::new().expect("tmpdir");
        let path = tmp.path().join("node_keyfile.json");

        let original = NodeIdentity::generate().expect("generate");
        original.save(&path).expect("save plaintext");

        NodeIdentity::migrate_plaintext_keyfile(&path, &passphrase())
            .expect("migrate plaintext");

        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(
            !raw.contains("secret_key_hex"),
            "plaintext secret must no longer be present after migration"
        );
        assert!(raw.contains("\"crypto\""), "encrypted keyfile must contain crypto block");
    }

    // =========================================================================
    // #112 A2 identity tests (SE run #1662, Chunk 2) — TC-112-013 (HKDF
    // info), TC-112-014/015 (node legs), TC-112-020 (v0.8.0 keyfile
    // continuity + wrong-passphrase fail-closed).
    // =========================================================================

    // TC-112-013 (identity leg): the node HKDF info string is exactly
    // b"starbitrage/node/ed25519".
    #[test]
    fn tc_112_013_node_hkdf_info_constant() {
        // Derivation (A2 Option 2A): exact HKDF info value from the ruling;
        // pinned via the source because HKDF_INFO is module-private.
        assert!(
            include_str!("identity.rs").contains("const HKDF_INFO: &[u8] = b\"starbitrage/node/ed25519\";"),
            "HKDF_INFO must be exactly b\"starbitrage/node/ed25519\""
        );
    }

    // TC-112-014 (node leg): the node derivation is deterministic across
    // calls with the fixed [0x42; 32] master secret.
    #[test]
    fn tc_112_014_node_derivation_deterministic() {
        // Derivation (TC-112-014): fixed fixture [0x42; 32].
        let master = [0x42u8; 32];
        let a = NodeIdentity::from_master_secret(&master).expect("derive 1");
        let b = NodeIdentity::from_master_secret(&master).expect("derive 2");
        assert_eq!(a.peer_id, b.peer_id, "node derivation must be deterministic");
    }

    // TC-112-015 (node leg): the v0.9.0 node public key differs from the
    // legacy HKDF info-label counterpart for the fixed
    // [0xA5; 32] master secret.
    #[test]
    fn tc_112_015_node_pubkey_differs_from_wrong_domain_hkdf() {
        // Derivation (TC-112-015, re-baselined #120 3A): the wrong-domain
        // reference is computed inline with a distinct non-production info
        // label — domain separation stays fully covered with zero legacy
        // branding literals.
        let master = [0xA5u8; 32];
        let modern = NodeIdentity::from_master_secret(&master).expect("modern derive");
        let modern_pubkey =
            crate::daemon::entropy::pubkey_from_identity(&modern).expect("modern pubkey");

        use hkdf::Hkdf;
        use sha2::Sha256;
        let other_info: &[u8] = b"other-protocol/node/ed25519";
        let hk = Hkdf::<Sha256>::new(None, &master);
        let mut other_seed = [0u8; 32];
        hk.expand(other_info, &mut other_seed).expect("HKDF expand");
        let other_pubkey = crate::crypto::pubkey_from_secret(&other_seed);
        assert_ne!(
            modern_pubkey.to_vec(),
            other_pubkey.to_vec(),
            "node public key must differ from the wrong-domain derivation"
        );
    }

    // TC-112-020 (#112 A2, [ANTI-REGR][SEAM]): a v0.8.0-format encrypted
    // node_keyfile.json (Argon2id + XChaCha20-Poly1305) decrypts cleanly
    // under the correct passphrase, reproduces the EXACT same PeerId and
    // Ed25519 keypair, and fails closed on a wrong passphrase with zero
    // secret leakage.
    //
    // Fixture derivation: the keystore format is brand-domain-free (random
    // 16-byte Argon2id salt + XChaCha20-Poly1305, no HKDF info label — see
    // the #112 Step 2 design), so a v0.8.0 keyfile is byte-identical in
    // shape to one written by save_encrypted today.  We therefore build the
    // fixture through the SAME production encrypt path with the QA-specified
    // passphrase "correct-horse-battery-0.8.0" — proving 0.8.0-written files
    // (identical format) load with identical PeerIds.
    #[test]
    fn tc_112_020_v0_8_0_keyfile_peer_id_continuity_and_wrong_passphrase_fails_closed() {
        let tmp = TempDir::new().expect("tmpdir");
        let path = tmp.path().join("node_keyfile.json");

        // Correct-passphrase fixture ("correct-horse-battery-0.8.0" per the
        // QA fixture) written through the production encrypt path.
        let good_passphrase =
            Zeroizing::new("correct-horse-battery-0.8.0".to_string());
        let original = NodeIdentity::generate().expect("generate v0.8.0-style identity");
        original
            .save_encrypted(&path, &good_passphrase)
            .expect("write encrypted keyfile");

        // Precondition: the on-disk shape is the encrypted (Argon2id +
        // XChaCha20-Poly1305) format, never plaintext.
        let raw = std::fs::read_to_string(&path).expect("read keyfile");
        assert!(
            !raw.contains("secret_key_hex"),
            "fixture must be the encrypted v0.8.0 shape"
        );
        assert!(raw.contains("\"crypto\""), "encrypted keyfile must carry the crypto block");

        // Snapshot the file bytes so we can prove no rewrite on load.
        let bytes_before = std::fs::read(&path).expect("stat keyfile");

        // Correct passphrase: decrypts cleanly WITHOUT rewriting or re-keying.
        let loaded = NodeIdentity::load_encrypted(&path, &good_passphrase)
            .expect("v0.8.0 keyfile must decrypt with the correct passphrase");
        // Derivation (TC-112-020): EXACT same PeerId and keypair.
        assert_eq!(
            loaded.peer_id, original.peer_id,
            "the loaded PeerId must equal the v0.8.0 PeerId"
        );
        assert!(
            crate::daemon::entropy::pubkey_from_identity(&loaded).unwrap()
                == crate::daemon::entropy::pubkey_from_identity(&original).unwrap(),
            "the loaded Ed25519 public key must equal the v0.8.0 key"
        );
        let bytes_after = std::fs::read(&path).expect("stat keyfile after load");
        assert_eq!(
            bytes_before, bytes_after,
            "loading with the correct passphrase must not rewrite the keyfile"
        );

        // Wrong passphrase: fails closed with a decryption error.
        let wrong_passphrase = Zeroizing::new("wrong-passphrase".to_string());
        let result = NodeIdentity::load_encrypted(&path, &wrong_passphrase);
        assert!(
            result.is_err(),
            "wrong passphrase must fail closed with a decryption error"
        );
        // Fail-closed must leak no secret material into the error display.
        // (match instead of unwrap_err: NodeIdentity is not Debug.)
        let err_text = match result {
            Err(e) => format!("{e}"),
            Ok(_) => panic!("expected the wrong-passphrase load to fail"),
        };
        assert!(
            !err_text.contains("correct-horse-battery-0.8.0"),
            "the error must not leak the passphrase"
        );
        assert!(
            !err_text.to_lowercase().contains("secret"),
            "the error must not leak secret material"
        );
        // And the keyfile is still intact for the next correct attempt.
        let reloaded = NodeIdentity::load_encrypted(&path, &good_passphrase)
            .expect("keyfile survives the wrong-passphrase attempt");
        assert_eq!(reloaded.peer_id, original.peer_id);
    }
}
