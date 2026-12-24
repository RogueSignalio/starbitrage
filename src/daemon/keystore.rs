//! Encrypted keystore for node key material (issue #84, SPEC §7.10).
//!
//! Uses Argon2id (64 MiB, t=3, p=4) to derive a 32-byte key from a passphrase,
//! then XChaCha20-Poly1305 to encrypt the 32-byte Ed25519 secret key.  Each
//! keyfile carries its own random salt and a unique random 192-bit nonce.

use std::fmt;
use std::path::Path;

use anyhow::{bail, Context, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    aead::{Aead, AeadCore, KeyInit, OsRng},
    XChaCha20Poly1305, XNonce,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

/// On-disk encrypted keyfile version.
pub const ENCRYPTED_KEYFILE_VERSION: u32 = 2;

/// KDF algorithm required by this implementation.
pub const KDF_ALGORITHM: &str = "argon2id";

/// AEAD algorithm required by this implementation.
pub const CIPHER_ALGORITHM: &str = "xchacha20-poly1305";

/// Argon2id memory cost, in KiB (64 MiB).
pub const KDF_MEMORY: u32 = 65536;

/// Argon2id iteration count.
pub const KDF_ITERATIONS: u32 = 3;

/// Argon2id parallelism factor.
pub const KDF_PARALLELISM: u32 = 4;

/// Derived key length in bytes (XChaCha20-Poly1305 key size).
pub const KEY_LEN: usize = 32;

/// Salt length in bytes.  16 bytes is the minimum recommended for Argon2id;
/// anything shorter is rejected as a downgrade attempt.
pub const SALT_LEN: usize = 16;

/// Ed25519 secret key length in bytes.
pub const SECRET_LEN: usize = 32;

/// XChaCha20-Poly1305 nonce length in bytes.
pub const NONCE_LEN: usize = 24;

/// Errors returned by the keystore layer.  Messages are intentionally free of
/// secret-bearing values (passphrase, raw ciphertext, derived key material).
#[derive(Debug)]
pub enum KeystoreError {
    EmptyPassphrase,
    InvalidKdfAlgorithm(String),
    MemoryBelowFloor(u32),
    IterationsBelowFloor(u32),
    ParallelismBelowFloor(u32),
    SaltTooShort(usize),
    MalformedKeyfile(String),
    DecryptionFailed,
}

impl fmt::Display for KeystoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeystoreError::EmptyPassphrase => {
                write!(f, "keystore passphrase is empty")
            }
            KeystoreError::InvalidKdfAlgorithm(algo) => {
                write!(f, "unsupported kdf algorithm: '{}'", algo)
            }
            KeystoreError::MemoryBelowFloor(v) => {
                write!(f, "kdf parameter memory is below the minimum: {}", v)
            }
            KeystoreError::IterationsBelowFloor(v) => {
                write!(f, "kdf parameter iterations is below the minimum: {}", v)
            }
            KeystoreError::ParallelismBelowFloor(v) => {
                write!(f, "kdf parameter parallelism is below the minimum: {}", v)
            }
            KeystoreError::SaltTooShort(len) => {
                write!(f, "kdf salt length is below the minimum: {}", len)
            }
            KeystoreError::MalformedKeyfile(msg) => {
                write!(f, "malformed keystore: {}", msg)
            }
            KeystoreError::DecryptionFailed => {
                write!(f, "keystore decryption failed: wrong passphrase or corrupted keyfile")
            }
        }
    }
}

impl std::error::Error for KeystoreError {}

/// Argon2id KDF parameters stored with the keyfile.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KdfParams {
    pub memory: u32,
    pub iterations: u32,
    pub parallelism: u32,
    /// Hex-encoded salt bytes.
    pub salt: String,
}

/// Crypto block of the encrypted keyfile.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Crypto {
    pub cipher: String,
    pub ciphertext: String,
    pub kdf: String,
    pub kdfparams: KdfParams,
}

/// Full encrypted keyfile JSON structure.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncryptedKeyfile {
    pub version: u32,
    pub key_type: String,
    pub public_key: String,
    pub crypto: Crypto,
}

impl Default for KdfParams {
    fn default() -> Self {
        Self {
            memory: KDF_MEMORY,
            iterations: KDF_ITERATIONS,
            parallelism: KDF_PARALLELISM,
            salt: String::new(),
        }
    }
}

/// Validate stored KDF parameters against the compiled-in hard floor.
///
/// Anything below the floor is rejected before the parameters are ever passed
/// to Argon2id (issue #84 ruling, 2026-10-02).
pub fn validate_kdf_params(
    kdf: &str,
    params: &KdfParams,
) -> std::result::Result<(), KeystoreError> {
    if kdf != KDF_ALGORITHM {
        return Err(KeystoreError::InvalidKdfAlgorithm(kdf.to_string()));
    }
    if params.memory < KDF_MEMORY {
        return Err(KeystoreError::MemoryBelowFloor(params.memory));
    }
    if params.iterations < KDF_ITERATIONS {
        return Err(KeystoreError::IterationsBelowFloor(params.iterations));
    }
    if params.parallelism < KDF_PARALLELISM {
        return Err(KeystoreError::ParallelismBelowFloor(params.parallelism));
    }

    let salt_bytes = hex::decode(&params.salt)
        .map_err(|_| KeystoreError::SaltTooShort(0))?;
    if salt_bytes.len() < SALT_LEN {
        return Err(KeystoreError::SaltTooShort(salt_bytes.len()));
    }

    Ok(())
}

/// Derive a 32-byte key from `passphrase` and `salt` using Argon2id at the
/// compiled-in floor parameters.
fn derive_key(
    passphrase: &Zeroizing<String>,
    salt: &[u8],
) -> std::result::Result<[u8; KEY_LEN], KeystoreError> {
    if passphrase.is_empty() {
        return Err(KeystoreError::EmptyPassphrase);
    }

    let params = Params::new(KDF_MEMORY, KDF_ITERATIONS, KDF_PARALLELISM, Some(KEY_LEN))
        .map_err(|e| KeystoreError::MalformedKeyfile(format!("argon2 params: {}", e)))?;
    let argon2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);

    let mut key = [0u8; KEY_LEN];
    argon2
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| KeystoreError::MalformedKeyfile(format!("argon2 derivation: {}", e)))?;
    Ok(key)
}

/// Encrypt a 32-byte Ed25519 secret key with the supplied passphrase.
pub fn encrypt_secret(
    secret: &[u8; SECRET_LEN],
    passphrase: &Zeroizing<String>,
    key_type: &str,
    public_key: &str,
) -> Result<EncryptedKeyfile> {
    if passphrase.is_empty() {
        bail!(KeystoreError::EmptyPassphrase);
    }

    let mut salt = [0u8; SALT_LEN];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut salt);

    let key = derive_key(passphrase, &salt)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key)
        .map_err(|e| KeystoreError::MalformedKeyfile(format!("cipher key: {}", e)))?;

    let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
    let ciphertext = cipher
        .encrypt(&nonce, secret.as_slice())
        .map_err(|e| KeystoreError::MalformedKeyfile(format!("encrypt: {}", e)))?;

    // Store the 24-byte nonce prefix followed by the ciphertext+tag so the
    // keyfile is self-contained and a separate nonce field is not needed.
    let mut payload = nonce.to_vec();
    payload.extend_from_slice(&ciphertext);

    Ok(EncryptedKeyfile {
        version: ENCRYPTED_KEYFILE_VERSION,
        key_type: key_type.to_string(),
        public_key: public_key.to_string(),
        crypto: Crypto {
            cipher: CIPHER_ALGORITHM.to_string(),
            ciphertext: hex::encode(&payload),
            kdf: KDF_ALGORITHM.to_string(),
            kdfparams: KdfParams {
                memory: KDF_MEMORY,
                iterations: KDF_ITERATIONS,
                parallelism: KDF_PARALLELISM,
                salt: hex::encode(&salt),
            },
        },
    })
}

/// Decrypt a 32-byte Ed25519 secret key from an encrypted keyfile.
pub fn decrypt_secret(
    keyfile: &EncryptedKeyfile,
    passphrase: &Zeroizing<String>,
) -> std::result::Result<[u8; SECRET_LEN], KeystoreError> {
    if passphrase.is_empty() {
        return Err(KeystoreError::EmptyPassphrase);
    }

    validate_kdf_params(&keyfile.crypto.kdf, &keyfile.crypto.kdfparams)?;

    let salt = hex::decode(&keyfile.crypto.kdfparams.salt)
        .map_err(|_| KeystoreError::SaltTooShort(0))?;
    let ciphertext = hex::decode(&keyfile.crypto.ciphertext)
        .map_err(|_| KeystoreError::MalformedKeyfile("ciphertext is not valid hex".into()))?;

    let key = derive_key(passphrase, &salt)?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key)
        .map_err(|e| KeystoreError::MalformedKeyfile(format!("cipher key: {}", e)))?;

    // Ciphertext stores nonce || cipher+tag.
    if ciphertext.len() < NONCE_LEN + 16 {
        return Err(KeystoreError::MalformedKeyfile(
            "ciphertext too short to contain nonce and tag".into(),
        ));
    }
    let (nonce_slice, cipher_and_tag) = ciphertext.split_at(NONCE_LEN);
    let nonce = XNonce::from_slice(nonce_slice);

    let plaintext = cipher
        .decrypt(nonce, cipher_and_tag)
        .map_err(|_| KeystoreError::DecryptionFailed)?;

    if plaintext.len() != SECRET_LEN {
        return Err(KeystoreError::MalformedKeyfile(format!(
            "decrypted secret length is {} (expected {})",
            plaintext.len(),
            SECRET_LEN
        )));
    }

    let mut secret = [0u8; SECRET_LEN];
    secret.copy_from_slice(&plaintext);
    Ok(secret)
}

/// Read an encrypted keyfile from disk.
pub fn load_encrypted_keyfile(path: &Path) -> Result<EncryptedKeyfile> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read encrypted keyfile: {}", path.display()))?;
    let keyfile: EncryptedKeyfile = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse encrypted keyfile: {}", path.display()))?;
    Ok(keyfile)
}

/// Write an encrypted keyfile to disk with mode 0600 on Unix.
pub fn save_encrypted_keyfile(path: &Path, keyfile: &EncryptedKeyfile) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory: {}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(keyfile).context("failed to serialize keyfile")?;
    write_restricted(path, json.as_bytes())
}

/// True if `path` contains the encrypted keyfile format (has a `crypto` block).
pub fn is_encrypted_keyfile(path: &Path) -> bool {
    let raw = match std::fs::read_to_string(path) {
        Ok(r) => r,
        Err(_) => return false,
    };
    is_encrypted_keyfile_json(&raw)
}

/// True if the JSON string represents the encrypted keyfile format.
pub fn is_encrypted_keyfile_json(raw: &str) -> bool {
    let value: serde_json::Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(_) => return false,
    };
    value.get("crypto").and_then(|c| c.as_object()).is_some()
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
// Tests — issue #84 encrypted keystore
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_secret() -> [u8; SECRET_LEN] {
        let mut s = [0u8; SECRET_LEN];
        for (i, b) in s.iter_mut().enumerate() {
            *b = i as u8;
        }
        s
    }

    fn sample_passphrase() -> Zeroizing<String> {
        Zeroizing::new("correct horse battery staple".to_string())
    }

    // TC-84-001: argon2/chacha20poly1305 present and round-trip works.
    #[test]
    fn tc_84_001_roundtrip() {
        let secret = sample_secret();
        let passphrase = sample_passphrase();
        let keyfile = encrypt_secret(&secret, &passphrase, "node", "ed25519:pub")
            .expect("encrypt should succeed");
        let recovered = decrypt_secret(&keyfile, &passphrase).expect("decrypt should succeed");
        assert_eq!(secret, recovered);
    }

    // TC-84-002: KDF params match spec exactly.
    #[test]
    fn tc_84_002_kdf_params_match_spec() {
        let keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub")
            .expect("encrypt should succeed");
        assert_eq!(keyfile.crypto.kdfparams.memory, KDF_MEMORY);
        assert_eq!(keyfile.crypto.kdfparams.iterations, KDF_ITERATIONS);
        assert_eq!(keyfile.crypto.kdfparams.parallelism, KDF_PARALLELISM);
    }

    // TC-84-003: nonce is unique per encryption operation.
    #[test]
    fn tc_84_003_nonce_unique() {
        let secret = sample_secret();
        let passphrase = sample_passphrase();
        let kf1 = encrypt_secret(&secret, &passphrase, "node", "ed25519:pub").unwrap();
        let kf2 = encrypt_secret(&secret, &passphrase, "node", "ed25519:pub").unwrap();

        // The first 24 bytes of the ciphertext payload are the nonce.
        let nonce1 = &kf1.crypto.ciphertext[..NONCE_LEN * 2];
        let nonce2 = &kf2.crypto.ciphertext[..NONCE_LEN * 2];
        assert_ne!(nonce1, nonce2, "nonce must be unique per encryption");
    }

    // TC-84-004: salt is unique per keyfile even with the same passphrase.
    #[test]
    fn tc_84_004_salt_unique() {
        let passphrase = sample_passphrase();
        let kf1 = encrypt_secret(&sample_secret(), &passphrase, "node", "ed25519:pub1").unwrap();
        let kf2 = encrypt_secret(&sample_secret(), &passphrase, "node", "ed25519:pub2").unwrap();
        assert_ne!(
            kf1.crypto.kdfparams.salt, kf2.crypto.kdfparams.salt,
            "salt must differ for two keyfiles with the same passphrase"
        );
    }

    // TC-84-005: wrong passphrase fails cleanly without exposing key material.
    #[test]
    fn tc_84_005_wrong_passphrase_fails_cleanly() {
        let keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub")
            .unwrap();
        let wrong = Zeroizing::new("this is not the passphrase".to_string());
        let err = decrypt_secret(&keyfile, &wrong).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("wrong passphrase") || msg.contains("decryption failed"),
            "error should indicate decryption failure: {}",
            msg
        );
        assert!(!msg.contains(&*wrong), "error must not contain the passphrase");
        match err {
            KeystoreError::DecryptionFailed => {}
            other => panic!("expected DecryptionFailed, got {:?}", other),
        }
    }

    // TC-84-006: malformed/truncated keystore JSON is rejected without panic.
    #[test]
    fn tc_84_006_malformed_json_rejected() {
        let truncated = r#"{"version":2,"key_type":"node","public_key":"ed25519:pub","crypto":{"cipher":"xchacha20-poly1305","ciphertext":""#;
        let result: Result<EncryptedKeyfile, _> = serde_json::from_str(truncated);
        assert!(result.is_err(), "truncated JSON must be rejected");

        let missing_field = r#"{"version":2,"key_type":"node","public_key":"ed25519:pub"}"#;
        let result: Result<EncryptedKeyfile, _> = serde_json::from_str(missing_field);
        assert!(result.is_err(), "missing crypto block must be rejected");
    }

    // TC-84-007: decrypt at the compiled-in floor succeeds.
    #[test]
    fn tc_84_007_at_floor_accepts() {
        let keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub")
            .unwrap();
        assert_eq!(keyfile.crypto.kdfparams.memory, KDF_MEMORY);
        assert_eq!(keyfile.crypto.kdfparams.iterations, KDF_ITERATIONS);
        assert_eq!(keyfile.crypto.kdfparams.parallelism, KDF_PARALLELISM);
        let recovered = decrypt_secret(&keyfile, &sample_passphrase()).unwrap();
        assert_eq!(recovered, sample_secret());
    }

    // TC-84-007b: memory below floor rejected before derivation.
    #[test]
    fn tc_84_007b_memory_below_floor_rejected() {
        let mut keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub").unwrap();
        keyfile.crypto.kdfparams.memory = KDF_MEMORY / 2;
        let err = decrypt_secret(&keyfile, &sample_passphrase()).unwrap_err();
        assert!(matches!(err, KeystoreError::MemoryBelowFloor(_)), "got {:?}", err);
        assert!(err.to_string().contains("memory"));
    }

    // TC-84-007c: iterations below floor rejected before derivation.
    #[test]
    fn tc_84_007c_iterations_below_floor_rejected() {
        let mut keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub").unwrap();
        keyfile.crypto.kdfparams.iterations = 1;
        let err = decrypt_secret(&keyfile, &sample_passphrase()).unwrap_err();
        assert!(matches!(err, KeystoreError::IterationsBelowFloor(_)), "got {:?}", err);
        assert!(err.to_string().contains("iterations"));
    }

    // TC-84-007d: parallelism below floor rejected before derivation.
    #[test]
    fn tc_84_007d_parallelism_below_floor_rejected() {
        let mut keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub").unwrap();
        keyfile.crypto.kdfparams.parallelism = 1;
        let err = decrypt_secret(&keyfile, &sample_passphrase()).unwrap_err();
        assert!(matches!(err, KeystoreError::ParallelismBelowFloor(_)), "got {:?}", err);
        assert!(err.to_string().contains("parallelism"));
    }

    // TC-84-007e: salt length below minimum rejected before derivation.
    #[test]
    fn tc_84_007e_salt_too_short_rejected() {
        let mut keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub").unwrap();
        keyfile.crypto.kdfparams.salt = hex::encode(&[0u8; 8]);
        let err = decrypt_secret(&keyfile, &sample_passphrase()).unwrap_err();
        assert!(matches!(err, KeystoreError::SaltTooShort(_)), "got {:?}", err);
        assert!(err.to_string().contains("salt length"));
    }

    // TC-84-007f: unknown KDF algorithm rejected before derivation.
    #[test]
    fn tc_84_007f_unknown_kdf_rejected() {
        let mut keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub").unwrap();
        keyfile.crypto.kdf = "pbkdf2".to_string();
        let err = decrypt_secret(&keyfile, &sample_passphrase()).unwrap_err();
        assert!(matches!(err, KeystoreError::InvalidKdfAlgorithm(_)), "got {:?}", err);
        assert!(err.to_string().contains("kdf algorithm"));
    }

    // TC-84-007g: below-floor rejection messages name the parameter and leak
    // no secret material.
    #[test]
    fn tc_84_007g_errors_name_parameter_without_secrets() {
        let passphrase = sample_passphrase();
        let cases: Vec<(&str, Box<dyn Fn(&mut EncryptedKeyfile)>)> = vec![
            ("memory", Box::new(|kf| kf.crypto.kdfparams.memory = KDF_MEMORY / 2)),
            ("iterations", Box::new(|kf| kf.crypto.kdfparams.iterations = 1)),
            ("parallelism", Box::new(|kf| kf.crypto.kdfparams.parallelism = 1)),
            ("salt length", Box::new(|kf| kf.crypto.kdfparams.salt = hex::encode(&[0u8; 8]))),
            ("kdf algorithm", Box::new(|kf| kf.crypto.kdf = "pbkdf2".to_string())),
        ];

        for (expected_name, mutate) in cases {
            let mut keyfile = encrypt_secret(&sample_secret(), &passphrase, "node", "ed25519:pub").unwrap();
            mutate(&mut keyfile);
            let err = decrypt_secret(&keyfile, &passphrase).unwrap_err();
            let msg = err.to_string();
            assert!(
                msg.contains(expected_name),
                "error should name '{}', got: {}",
                expected_name,
                msg
            );
            assert!(!msg.contains(&*passphrase), "error leaks passphrase: {}", msg);
            assert!(!msg.contains(&keyfile.crypto.ciphertext), "error leaks ciphertext: {}", msg);
        }
    }

    // TC-84-007h: compiled-in floor matches SPEC.md §7.10 exactly.
    #[test]
    fn tc_84_007h_floor_matches_spec() {
        assert_eq!(KDF_MEMORY, 65536, "memory floor must be 64 MiB (65536 KiB)");
        assert_eq!(KDF_ITERATIONS, 3);
        assert_eq!(KDF_PARALLELISM, 4);
    }

    // TC-84-015: empty passphrase is rejected by the keystore primitive.
    #[test]
    fn tc_84_015_empty_passphrase_rejected() {
        let empty = Zeroizing::new(String::new());
        let err = encrypt_secret(&sample_secret(), &empty, "node", "ed25519:pub").unwrap_err();
        assert!(matches!(err.downcast_ref::<KeystoreError>(), Some(KeystoreError::EmptyPassphrase)));

        let keyfile = encrypt_secret(&sample_secret(), &sample_passphrase(), "node", "ed25519:pub").unwrap();
        let err = decrypt_secret(&keyfile, &empty).unwrap_err();
        assert!(matches!(err, KeystoreError::EmptyPassphrase));
    }

    // TC-84-018: passphrase buffers are zeroized (API contract).
    #[test]
    fn tc_84_018_passphrase_zeroized_api_contract() {
        // The public API accepts Zeroizing<String>, ensuring the caller can
        // clear the passphrase buffer on drop.  This test exercises that path.
        let passphrase = Zeroizing::new("zeroize-me".to_string());
        let keyfile = encrypt_secret(&sample_secret(), &passphrase, "node", "ed25519:pub").unwrap();
        let _ = decrypt_secret(&keyfile, &passphrase).unwrap();
        // Compile-time guarantee: both functions require Zeroizing<String>.
        let _: Zeroizing<String> = passphrase;
    }
}
