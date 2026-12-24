//! On-disk storage for node-key rotation records (issue #80, SPEC §7.9).
//!
//! Rotation records are stored as JSON in `<data_dir>/key_rotations.json`.
//! The file format is an array of records, each with hex-encoded pubkeys and
//! base64-encoded signatures so the store is plain-text friendly without
//! losing byte-exactness.

use anyhow::{Context, Result};
use std::path::Path;

use crate::crypto::RotationRecord;

/// File name for the rotation-chain store inside the data directory.
pub const ROTATION_STORE_FILE: &str = "key_rotations.json";

/// JSON-friendly representation of a [`RotationRecord`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct StoredRotationRecord {
    old_pubkey: String,
    new_pubkey: String,
    new_peer_id: String,
    nonce: String,
    timestamp: i64,
    signature_old: String,
    signature_new: String,
    witnesses: Vec<StoredRotationWitness>,
}

/// JSON-friendly representation of a [`RotationWitness`].
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
struct StoredRotationWitness {
    pubkey: String,
    signature: String,
}

fn hex32(bytes: &[u8]) -> Result<[u8; 32]> {
    let decoded = hex::decode(bytes).context("invalid hex")?;
    let len = decoded.len();
    decoded
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected 32 bytes, got {}", len))
}

fn hex64(bytes: &[u8]) -> Result<[u8; 64]> {
    let decoded = hex::decode(bytes).context("invalid hex")?;
    let len = decoded.len();
    decoded
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected 64 bytes, got {}", len))
}

impl From<&RotationRecord> for StoredRotationRecord {
    fn from(r: &RotationRecord) -> Self {
        Self {
            old_pubkey: hex::encode(r.old_pubkey),
            new_pubkey: hex::encode(r.new_pubkey),
            new_peer_id: r.new_peer_id.clone(),
            nonce: hex::encode(r.nonce),
            timestamp: r.timestamp,
            signature_old: hex::encode(r.signature_old),
            signature_new: hex::encode(r.signature_new),
            witnesses: r.witnesses.iter().map(Into::into).collect(),
        }
    }
}

impl From<&crate::crypto::RotationWitness> for StoredRotationWitness {
    fn from(w: &crate::crypto::RotationWitness) -> Self {
        Self {
            pubkey: hex::encode(w.pubkey),
            signature: hex::encode(w.signature),
        }
    }
}

impl TryFrom<&StoredRotationRecord> for RotationRecord {
    type Error = anyhow::Error;

    fn try_from(s: &StoredRotationRecord) -> Result<Self, Self::Error> {
        Ok(RotationRecord {
            old_pubkey: hex32(s.old_pubkey.as_bytes())?,
            new_pubkey: hex32(s.new_pubkey.as_bytes())?,
            new_peer_id: s.new_peer_id.clone(),
            nonce: hex32(s.nonce.as_bytes())?,
            timestamp: s.timestamp,
            signature_old: hex64(s.signature_old.as_bytes())?,
            signature_new: hex64(s.signature_new.as_bytes())?,
            witnesses: s
                .witnesses
                .iter()
                .map(|w| w.try_into())
                .collect::<Result<Vec<_>>>()?,
        })
    }
}

impl TryFrom<&StoredRotationWitness> for crate::crypto::RotationWitness {
    type Error = anyhow::Error;

    fn try_from(s: &StoredRotationWitness) -> Result<Self, Self::Error> {
        Ok(crate::crypto::RotationWitness {
            pubkey: hex32(s.pubkey.as_bytes())?,
            signature: hex64(s.signature.as_bytes())?,
        })
    }
}

/// Load rotation records from `path`.
///
/// Returns an empty vector if the file does not exist.  Returns an error if
/// the file exists but cannot be parsed.
pub fn load_rotation_store(path: &Path) -> Result<Vec<RotationRecord>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read rotation store: {}", path.display()))?;
    if raw.trim().is_empty() {
        return Ok(Vec::new());
    }
    let stored: Vec<StoredRotationRecord> = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse rotation store: {}", path.display()))?;
    stored
        .iter()
        .map(|s| s.try_into())
        .collect::<Result<Vec<_>>>()
}

/// Save rotation records to `path` atomically.
pub fn save_rotation_store(path: &Path, records: &[RotationRecord]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("failed to create directory: {}", parent.display()))?;
    }
    let stored: Vec<StoredRotationRecord> = records.iter().map(Into::into).collect();
    let json = serde_json::to_string_pretty(&stored)
        .context("failed to serialize rotation store")?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)
        .with_context(|| format!("failed to write rotation store temp: {}", tmp.display()))?;
    std::fs::rename(&tmp, path)
        .with_context(|| format!("failed to finalize rotation store: {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::create_rotation_link;
    use tempfile::TempDir;

    fn make_secret() -> [u8; 32] {
        let mut b = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut b);
        b
    }

    #[test]
    fn round_trip_rotation_store() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("key_rotations.json");
        let old = make_secret();
        let new = make_secret();
        let record = create_rotation_link(&old, &new, "12D3KooWtest", &[1u8; 32], 1_700_000_000);

        save_rotation_store(&path, &[record.clone()]).unwrap();
        let loaded = load_rotation_store(&path).unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].old_pubkey, record.old_pubkey);
        assert_eq!(loaded[0].new_pubkey, record.new_pubkey);
        assert_eq!(loaded[0].signature_old, record.signature_old);
        assert_eq!(loaded[0].signature_new, record.signature_new);
    }

    #[test]
    fn missing_store_returns_empty() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("nope.json");
        let loaded = load_rotation_store(&path).unwrap();
        assert!(loaded.is_empty());
    }
}
