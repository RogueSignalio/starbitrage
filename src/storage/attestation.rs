//! Attestation, re-attestation, and sighting-ledger storage (issue #80).
//!
//! This module provides the durable storage layer for:
//!   * the sighting ledger — durable `(peer_id, system_id, node_pubkey)` records
//!     used to detect identity conflicts across daemon restarts;
//!   * the re-attestation pass — scanning existing unsigned genesis-certificate
//!     rows and either signing them (when this node is the owner) or marking
//!     them `unverified-stale` after the configured timeout;
//!   * suspicion-signal plumbing stubs for the future #79 reputation engine.

use anyhow::{Context, Result};
use rusqlite::{Connection, params};

use crate::crypto;

// =============================================================================
// Sighting ledger
// =============================================================================

/// A single durable sighting of a `(peer_id, system_id, node_pubkey)` tuple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SightingRecord {
    pub peer_id: String,
    pub system_id: i64,
    pub node_pubkey: Vec<u8>,
    pub first_seen: i64,
    pub last_seen: i64,
}

/// Conflict shapes surfaced by the sighting ledger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SightingConflict {
    /// The same PeerId now claims a different node_pubkey for a system it
    /// previously bound, with no rotation attestation.
    KeyChanged {
        peer_id: String,
        system_id: i64,
        old_pubkey: Vec<u8>,
        new_pubkey: Vec<u8>,
    },
    /// A different PeerId now claims a system previously bound to another
    /// PeerId, with no rotation attestation.
    PeerIdChanged {
        system_id: i64,
        old_peer_id: String,
        new_peer_id: String,
    },
}

/// Ensure the sighting-ledger table and indexes exist.
pub fn ensure_sighting_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS sighting_ledger (
            peer_id TEXT NOT NULL,
            system_id INTEGER NOT NULL,
            node_pubkey BLOB NOT NULL,
            first_seen INTEGER NOT NULL,
            last_seen INTEGER NOT NULL,
            PRIMARY KEY (peer_id, system_id)
        );
        CREATE INDEX IF NOT EXISTS idx_sighting_system ON sighting_ledger(system_id);
        CREATE INDEX IF NOT EXISTS idx_sighting_peer ON sighting_ledger(peer_id);
        "#,
    )
    .context("failed to create sighting-ledger schema")?;
    Ok(())
}

/// Record (or refresh) a sighting.  Returns the persisted record.
///
/// `now` is a Unix timestamp in seconds.  On first sighting both `first_seen`
/// and `last_seen` are set to `now`; on subsequent sightings only `last_seen`
/// is updated.
pub fn record_sighting(
    conn: &Connection,
    peer_id: &str,
    system_id: i64,
    node_pubkey: &[u8],
    now: i64,
) -> Result<SightingRecord> {
    ensure_sighting_schema(conn)?;
    conn.execute(
        r#"
        INSERT INTO sighting_ledger (peer_id, system_id, node_pubkey, first_seen, last_seen)
        VALUES (?1, ?2, ?3, ?4, ?4)
        ON CONFLICT(peer_id, system_id) DO UPDATE SET
            last_seen = excluded.last_seen,
            node_pubkey = excluded.node_pubkey
        WHERE excluded.last_seen > sighting_ledger.last_seen
        "#,
        params![peer_id, system_id, node_pubkey, now],
    )
    .context("failed to record sighting")?;

    load_sighting(conn, peer_id, system_id)
        .and_then(|opt| opt.context("sighting disappeared after upsert"))
}

/// Load a single sighting by `(peer_id, system_id)`.
pub fn load_sighting(
    conn: &Connection,
    peer_id: &str,
    system_id: i64,
) -> Result<Option<SightingRecord>> {
    ensure_sighting_schema(conn)?;
    let mut stmt = conn.prepare(
        r#"
        SELECT peer_id, system_id, node_pubkey, first_seen, last_seen
        FROM sighting_ledger
        WHERE peer_id = ?1 AND system_id = ?2
        "#,
    )?;
    let row = stmt.query_row(params![peer_id, system_id], |row| {
        Ok(SightingRecord {
            peer_id: row.get(0)?,
            system_id: row.get(1)?,
            node_pubkey: row.get(2)?,
            first_seen: row.get(3)?,
            last_seen: row.get(4)?,
        })
    });
    match row {
        Ok(r) => Ok(Some(r)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Detect a conflict between the newly claimed `(peer_id, system_id, node_pubkey)`
/// and the durable sighting ledger.
///
/// Conflicts are:
///   * the same `peer_id` previously claimed a different `node_pubkey` for
///     `system_id`;
///   * the same `system_id` was previously claimed by a different `peer_id`.
///
/// If neither conflict exists the function returns `Ok(None)`.  A conflict is
/// only reported when the new claim differs from the stored one; re-asserting
/// the exact same tuple is not a conflict.
pub fn detect_conflict(
    conn: &Connection,
    peer_id: &str,
    system_id: i64,
    node_pubkey: &[u8],
) -> Result<Option<SightingConflict>> {
    ensure_sighting_schema(conn)?;

    // Same peer, different pubkey for the same system.
    if let Some(existing) = load_sighting(conn, peer_id, system_id)? {
        if existing.node_pubkey != node_pubkey {
            return Ok(Some(SightingConflict::KeyChanged {
                peer_id: peer_id.to_string(),
                system_id,
                old_pubkey: existing.node_pubkey,
                new_pubkey: node_pubkey.to_vec(),
            }));
        }
        // Exact match — no conflict to check further.
        return Ok(None);
    }

    // Same system, different peer_id.
    let mut stmt = conn.prepare(
        "SELECT peer_id, node_pubkey FROM sighting_ledger WHERE system_id = ?1",
    )?;
    let rows = stmt.query_map(params![system_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
    })?;
    for row in rows {
        let (stored_peer_id, _stored_pubkey) = row?;
        if stored_peer_id != peer_id {
            return Ok(Some(SightingConflict::PeerIdChanged {
                system_id,
                old_peer_id: stored_peer_id,
                new_peer_id: peer_id.to_string(),
            }));
        }
    }

    Ok(None)
}

// =============================================================================
// Suspicion reporter stub (#79 seam)
// =============================================================================

/// Trait through which #80 components emit hard-error-class suspicion signals
/// to the #79 reputation engine.
///
/// This is intentionally a minimal seam: chunk E will replace the no-op stub
/// with a real implementation that feeds `hard_err` EWMA increments.
pub trait SuspicionReporter: Send + Sync {
    /// Report a suspicion signal concerning `peer_id`.  Implementations must be
    /// cheap and must not panic; the caller is not required to await any
    /// asynchronous work.
    ///
    /// `peer_id` is the libp2p PeerId (base58 string) that the signal is about.
    /// It is supplied by the caller because several `SuspicionSignal` variants
    /// do not carry the peer identity themselves.
    fn report(&self, peer_id: &str, signal: &crypto::SuspicionSignal);
}

/// Default no-op reporter used until chunk E wires in the real #79 engine.
#[derive(Debug, Clone, Copy, Default)]
pub struct NullSuspicionReporter;

impl SuspicionReporter for NullSuspicionReporter {
    fn report(&self, _peer_id: &str, _signal: &crypto::SuspicionSignal) {}
}

// =============================================================================
// Ownership claim verification + sighting
// =============================================================================

/// Result of processing a verified ownership claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimResult {
    /// New sighting recorded.
    NewSighting(SightingRecord),
    /// Sighting refreshed (same tuple already known).
    Refreshed(SightingRecord),
}

/// Verify a signed ownership claim for `(peer_id, system_id, node_pubkey)` and,
/// if valid, record it in the sighting ledger.
///
/// The caller supplies the canonical `message` bytes and `domain` label that
/// were signed; this keeps the storage layer independent of the wire-level
/// announcement type defined in `daemon::protocol`.
pub fn verify_and_record_ownership_claim(
    conn: &Connection,
    peer_id: &str,
    system_id: i64,
    node_pubkey: &[u8],
    signature: &[u8],
    domain: &str,
    message: &[u8],
    now: i64,
    reporter: &dyn SuspicionReporter,
) -> Result<ClaimResult, crypto::SuspicionSignal> {
    let pubkey_arr: &[u8; 32] = node_pubkey
        .try_into()
        .map_err(|_| crypto::SuspicionSignal::InvalidBindingSignature)?;

    if !crypto::verify(pubkey_arr, domain, message, signature) {
        reporter.report(peer_id, &crypto::SuspicionSignal::InvalidBindingSignature);
        return Err(crypto::SuspicionSignal::InvalidBindingSignature);
    }

    if let Some(conflict) = detect_conflict(conn, peer_id, system_id, node_pubkey)
        .map_err(|_| crypto::SuspicionSignal::UnattestedOwnershipClaim)?
    {
        let signal = match conflict {
            SightingConflict::KeyChanged { peer_id, old_pubkey, new_pubkey, .. } => {
                crypto::SuspicionSignal::UnattestedKeyChange {
                    peer_id,
                    old_pubkey: old_pubkey.as_slice().try_into().unwrap_or([0u8; 32]),
                    new_pubkey: new_pubkey.as_slice().try_into().unwrap_or([0u8; 32]),
                }
            }
            SightingConflict::PeerIdChanged { .. } => {
                crypto::SuspicionSignal::UnattestedOwnershipClaim
            }
        };
        reporter.report(peer_id, &signal);
        return Err(signal);
    }

    let existing = load_sighting(conn, peer_id, system_id)
        .map_err(|_| crypto::SuspicionSignal::InvalidBindingSignature)?;

    let record = record_sighting(conn, peer_id, system_id, node_pubkey, now)
        .map_err(|_| crypto::SuspicionSignal::InvalidBindingSignature)?;

    match existing {
        Some(_) => Ok(ClaimResult::Refreshed(record)),
        None => Ok(ClaimResult::NewSighting(record)),
    }
}

// =============================================================================
// Re-attestation pass
// =============================================================================

const GENESIS_CERT_DOMAIN: &str = "starbitrage/genesis_certificate";

/// Canonical signed payload for a genesis certificate.
pub fn genesis_certificate_payload(
    system_id: i64,
    genome: &[u8],
    nonce: &[u8],
    node_pubkey: &[u8],
    created_at: i64,
) -> Vec<u8> {
    let mut payload = Vec::with_capacity(8 + 4 + genome.len() + 4 + nonce.len() + 4 + node_pubkey.len() + 8);
    payload.extend_from_slice(&system_id.to_be_bytes());
    payload.extend_from_slice(&(genome.len() as u32).to_be_bytes());
    payload.extend_from_slice(genome);
    payload.extend_from_slice(&(nonce.len() as u32).to_be_bytes());
    payload.extend_from_slice(nonce);
    payload.extend_from_slice(&(node_pubkey.len() as u32).to_be_bytes());
    payload.extend_from_slice(node_pubkey);
    payload.extend_from_slice(&created_at.to_be_bytes());
    payload
}

/// Sign a genesis certificate with the node's secret key.
pub fn sign_genesis_certificate(
    node_secret: &[u8; 32],
    system_id: i64,
    genome: &[u8],
    nonce: &[u8],
    node_pubkey: &[u8],
    created_at: i64,
) -> [u8; 64] {
    let payload = genesis_certificate_payload(system_id, genome, nonce, node_pubkey, created_at);
    crypto::sign(node_secret, GENESIS_CERT_DOMAIN, &payload)
}

/// Return true if a signature blob is a sentinel/placeholder value that must
/// not be accepted as a real signature.
pub fn is_sentinel_signature(signature: &[u8]) -> bool {
    signature.is_empty() || signature.iter().all(|b| *b == 0)
}

/// Row selection used by the re-attestation pass.
#[derive(Debug, Clone)]
struct PendingCertificate {
    id: i64,
    system_id: i64,
    genome: Vec<u8>,
    nonce: Vec<u8>,
    node_pubkey: Vec<u8>,
    node_signature: Option<Vec<u8>>,
    created_at: i64,
    status: String,
}

/// Outcome of a single re-attestation pass.
#[derive(Debug, Clone, Default)]
pub struct ReAttestationReport {
    /// Rows signed and flipped to `verified` in this pass.
    pub verified: Vec<i64>,
    /// Rows marked `unverified-stale` in this pass.
    pub marked_stale: Vec<i64>,
    /// Rows already `verified` and with a valid non-sentinel signature.
    pub already_verified: Vec<i64>,
}

/// Run the re-attestation pass over `genesis_certificates`.
///
/// * Rows whose `node_pubkey` matches the public key derived from
///   `node_secret` are considered reachable and are signed in place.
/// * Rows with a non-matching `node_pubkey` are considered reachable only if
///   the supplied `reachable` callback returns true for `(system_id, created_at)`.
///   For normal operation this callback should simply return false (we cannot
///   sign on behalf of another node); the parameter exists for tests that want
///   to simulate an unreachable owner.
/// * Unreachable rows whose `created_at` is older than or equal to
///   `timeout_secs` are marked `unverified-stale`.
/// * Rows already `verified` with a non-sentinel signature are left untouched.
pub fn run_re_attestation_pass(
    conn: &Connection,
    node_secret: &[u8; 32],
    timeout_secs: u64,
    now: i64,
    reachable: impl Fn(i64, i64) -> bool,
) -> Result<ReAttestationReport> {
    let node_pubkey = crypto::pubkey_from_secret(node_secret);
    let mut report = ReAttestationReport::default();

    let mut stmt = conn.prepare(
        r#"
        SELECT id, system_id, genome, nonce, node_pubkey, node_signature, created_at, status
        FROM genesis_certificates
        ORDER BY id
        "#,
    )?;

    let rows = stmt.query_map([], |row| {
        Ok(PendingCertificate {
            id: row.get(0)?,
            system_id: row.get(1)?,
            genome: row.get(2)?,
            nonce: row.get(3)?,
            node_pubkey: row.get(4)?,
            node_signature: row.get(5)?,
            created_at: row.get(6)?,
            status: row.get(7)?,
        })
    })?;

    for row in rows {
        let cert = row?;

        // Already verified with a real (non-sentinel) signature — nothing to do.
        if cert.status == "verified" {
            if let Some(ref sig) = cert.node_signature {
                if !is_sentinel_signature(sig) {
                    report.already_verified.push(cert.id);
                    continue;
                }
            }
        }
        // Any other row — including verified-but-sentinel, unverified, stale,
        // or NULL-signature rows — is eligible for re-attestation or stale-marking.

        let is_owner = cert.node_pubkey == node_pubkey.as_slice();
        let owner_reachable = is_owner || reachable(cert.system_id, cert.created_at);

        if owner_reachable {
            let sig = sign_genesis_certificate(
                node_secret,
                cert.system_id,
                &cert.genome,
                &cert.nonce,
                &cert.node_pubkey,
                cert.created_at,
            );
            conn.execute(
                r#"
                UPDATE genesis_certificates
                SET node_signature = ?1, status = 'verified'
                WHERE id = ?2
                "#,
                params![sig.as_slice(), cert.id],
            )
            .with_context(|| format!("failed to update certificate {}", cert.id))?;
            report.verified.push(cert.id);
        } else {
            let elapsed = now.saturating_sub(cert.created_at) as u64;
            if elapsed >= timeout_secs {
                conn.execute(
                    "UPDATE genesis_certificates SET status = 'unverified-stale' WHERE id = ?1",
                    params![cert.id],
                )
                .with_context(|| format!("failed to mark certificate {} stale", cert.id))?;
                report.marked_stale.push(cert.id);
            }
        }
    }

    Ok(report)
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::init_db;
    use crate::crypto::{pubkey_from_secret, sign};
    use rusqlite::params;
    use tempfile::TempDir;

    fn temp_db() -> (TempDir, Connection) {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("test.db");
        let conn = init_db(path.to_str().unwrap()).unwrap();
        (tmp, conn)
    }

    fn make_secret() -> [u8; 32] {
        let mut b = [0u8; 32];
        rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut b);
        b
    }

    fn insert_system(conn: &Connection, name: &str) -> i64 {
        conn.execute(
            "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'fallow')",
            params![name, vec![1u8; 128], vec![2u8; 64], vec![3u8; 32], vec![4u8; 16]],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    fn insert_genesis_certificate(
        conn: &Connection,
        system_id: i64,
        node_pubkey: &[u8],
        signature: Option<&[u8]>,
        created_at: i64,
        status: &str,
    ) -> i64 {
        conn.execute(
            r#"
            INSERT INTO genesis_certificates
            (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status)
            VALUES (?1, ?2, ?3, ?4, ?5, 'provisional', ?6, ?7)
            "#,
            params![system_id, vec![5u8; 128], vec![6u8; 16], node_pubkey, signature, created_at, status],
        )
        .unwrap();
        conn.last_insert_rowid()
    }

    // -------------------------------------------------------------------------
    // TC-80-019: first/last-seen timestamps persist across a daemon restart.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_019_sighting_persists_across_restart() {
        let (tmp, conn) = temp_db();
        let peer_id = "12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let system_id = insert_system(&conn, "sighting-sys");
        let pubkey = vec![7u8; 32];

        record_sighting(&conn, peer_id, system_id, &pubkey, 1_700_000_000).unwrap();

        // Re-open the database (simulating daemon restart).
        let db_path = tmp.path().join("test.db");
        drop(conn);
        let conn2 = init_db(db_path.to_str().unwrap()).unwrap();

        let loaded = load_sighting(&conn2, peer_id, system_id).unwrap().expect("sighting should persist");
        assert_eq!(loaded.peer_id, peer_id);
        assert_eq!(loaded.system_id, system_id);
        assert_eq!(loaded.node_pubkey, pubkey);
        assert_eq!(loaded.first_seen, 1_700_000_000);
        assert_eq!(loaded.last_seen, 1_700_000_000);

        // A later sighting updates last_seen but not first_seen.
        record_sighting(&conn2, peer_id, system_id, &pubkey, 1_700_000_300).unwrap();
        let refreshed = load_sighting(&conn2, peer_id, system_id).unwrap().unwrap();
        assert_eq!(refreshed.first_seen, 1_700_000_000, "first_seen must not change");
        assert_eq!(refreshed.last_seen, 1_700_000_300, "last_seen must update");
    }

    // -------------------------------------------------------------------------
    // TC-80-020: two different node_pubkeys claiming the same previously-bound
    // system produce a detectable conflict, not a silent overwrite.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_020_conflicting_pubkey_detected() {
        let (_tmp, conn) = temp_db();
        let peer_a = "peer-a";
        let system_id = insert_system(&conn, "conflict-sys");
        let pubkey1 = vec![10u8; 32];
        let pubkey2 = vec![11u8; 32];

        record_sighting(&conn, peer_a, system_id, &pubkey1, 1_700_000_000).unwrap();
        let conflict = detect_conflict(&conn, peer_a, system_id, &pubkey2).unwrap();
        assert!(
            matches!(&conflict, Some(SightingConflict::KeyChanged { peer_id, system_id: sid, .. }) if peer_id == peer_a && *sid == system_id),
            "expected KeyChanged conflict, got {:?}",
            conflict
        );
    }

    // -------------------------------------------------------------------------
    // TC-80-021: new PeerId announces a system previously bound to a different
    // PeerId, with no rotation attestation.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_021_new_peer_id_for_system_is_suspicious() {
        let (_tmp, conn) = temp_db();
        let peer_a = "peer-a";
        let peer_b = "peer-b";
        let system_id = insert_system(&conn, "ownership-sys");
        let pubkey = vec![20u8; 32];

        record_sighting(&conn, peer_a, system_id, &pubkey, 1_700_000_000).unwrap();
        let conflict = detect_conflict(&conn, peer_b, system_id, &pubkey).unwrap();
        assert!(
            matches!(&conflict, Some(SightingConflict::PeerIdChanged { system_id: sid, old_peer_id, new_peer_id }) if *sid == system_id && old_peer_id == peer_a && new_peer_id == peer_b),
            "expected PeerIdChanged conflict, got {:?}",
            conflict
        );
    }

    // -------------------------------------------------------------------------
    // TC-80-022: ownership claim with an invalid signature is rejected and
    // reported as a suspicion signal.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_022_invalid_ownership_claim_suspicious() {
        let (_tmp, conn) = temp_db();
        let peer_id = "peer-022";
        let system_id = insert_system(&conn, "claim-sys");
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let bad_sig = [0u8; 64];

        let msg = genesis_certificate_payload(system_id, &[0u8; 128], &[0u8; 16], &pubkey, 1);
        let result = verify_and_record_ownership_claim(
            &conn,
            peer_id,
            system_id,
            &pubkey,
            &bad_sig,
            GENESIS_CERT_DOMAIN,
            &msg,
            1_700_000_000,
            &NullSuspicionReporter,
        );
        assert!(
            matches!(result, Err(crate::crypto::SuspicionSignal::InvalidBindingSignature)),
            "expected InvalidBindingSignature suspicion; got {:?}",
            result
        );
    }

    // -------------------------------------------------------------------------
    // TC-80-023: suspicion-signal seam stub exists for chunk E.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_023_suspicion_reporter_seam_exists() {
        // The seam is the SuspicionReporter trait + NullSuspicionReporter.
        // A real #79 implementation will replace NullSuspicionReporter.
        let reporter = NullSuspicionReporter;
        reporter.report("12D3KooWAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", &crate::crypto::SuspicionSignal::InvalidBindingSignature);
        // Test passes if it compiles and the no-op runs without panic.
    }

    // -------------------------------------------------------------------------
    // TC-80-037: reachable unsigned rows are re-attested and flipped to
    // `verified` with a valid node_signature.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_037_reachable_rows_re_attested() {
        let (_tmp, conn) = temp_db();
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let system_id = insert_system(&conn, "reachable-sys");
        insert_genesis_certificate(&conn, system_id, &pubkey, None, 1_700_000_000, "unverified-stale");

        let report = run_re_attestation_pass(&conn, &secret, 604_800, 1_700_000_000, |_sid, _created| false).unwrap();
        assert_eq!(report.verified.len(), 1, "reachable row should be verified");

        let status: String = conn
            .query_row(
                "SELECT status FROM genesis_certificates WHERE system_id = ?1",
                params![system_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, "verified");

        let sig: Vec<u8> = conn
            .query_row(
                "SELECT node_signature FROM genesis_certificates WHERE system_id = ?1",
                params![system_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!sig.is_empty() && !sig.iter().all(|b| *b == 0));
    }

    // -------------------------------------------------------------------------
    // TC-80-037b: unreachable rows are marked `unverified-stale` after the
    // timeout, not deleted and not silently treated as verified.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_037b_unreachable_rows_marked_stale() {
        let (_tmp, conn) = temp_db();
        let other_secret = make_secret();
        let other_pubkey = pubkey_from_secret(&other_secret);
        let system_id = insert_system(&conn, "unreachable-sys");
        insert_genesis_certificate(&conn, system_id, &other_pubkey, None, 1_000_000_000, "unverified-stale");

        // Timeout = 7 days; elapsed = exactly 7 days.
        let report = run_re_attestation_pass(&conn, &make_secret(), 604_800, 1_000_000_000 + 604_800, |_sid, _created| false).unwrap();
        assert_eq!(report.marked_stale.len(), 1, "unreachable row should be marked stale");
        assert!(report.verified.is_empty());

        let status: String = conn
            .query_row(
                "SELECT status FROM genesis_certificates WHERE system_id = ?1",
                params![system_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, "unverified-stale");

        let sig: Option<Vec<u8>> = conn
            .query_row(
                "SELECT node_signature FROM genesis_certificates WHERE system_id = ?1",
                params![system_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(sig.is_none(), "stale row must remain unsigned");
    }

    // -------------------------------------------------------------------------
    // TC-80-037c: default timeout is 7 days and stale mark is applied only
    // AFTER the timeout elapses.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_037c_not_stale_before_timeout() {
        let (_tmp, conn) = temp_db();
        let other_secret = make_secret();
        let other_pubkey = pubkey_from_secret(&other_secret);
        let system_id = insert_system(&conn, "not-yet-stale-sys");
        insert_genesis_certificate(&conn, system_id, &other_pubkey, None, 1_000_000_000, "unverified-stale");

        // One second before the 7-day timeout.
        let report = run_re_attestation_pass(
            &conn,
            &make_secret(),
            604_800,
            1_000_000_000 + 604_800 - 1,
            |_sid, _created| false,
        )
        .unwrap();
        assert!(report.marked_stale.is_empty(), "row must not be stale before timeout");
        assert!(report.verified.is_empty());
    }

    // -------------------------------------------------------------------------
    // TC-80-037ci: boundary is inclusive — exactly 7 days marks stale.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_037ci_inclusive_boundary_marks_stale() {
        let (_tmp, conn) = temp_db();
        let other_secret = make_secret();
        let other_pubkey = pubkey_from_secret(&other_secret);
        let system_id = insert_system(&conn, "boundary-sys");
        insert_genesis_certificate(&conn, system_id, &other_pubkey, None, 1_000_000_000, "unverified-stale");

        let report = run_re_attestation_pass(
            &conn,
            &make_secret(),
            604_800,
            1_000_000_000 + 604_800,
            |_sid, _created| false,
        )
        .unwrap();
        assert_eq!(report.marked_stale.len(), 1, "row must be marked stale at exactly timeout");
    }

    // -------------------------------------------------------------------------
    // TC-80-037e: stale flag clears in place on successful re-attestation.
    // The SAME row id flips to verified with a real signature; row count is
    // unchanged.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_037e_stale_flag_clears_in_place() {
        let (_tmp, conn) = temp_db();
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let system_id = insert_system(&conn, "stale-restore-sys");
        let stale_row_id = insert_genesis_certificate(
            &conn,
            system_id,
            &pubkey,
            None,
            1_700_000_000,
            "unverified-stale",
        );

        let count_before: i64 = conn
            .query_row("SELECT COUNT(*) FROM genesis_certificates", [], |row| row.get(0))
            .unwrap();

        let report = run_re_attestation_pass(&conn, &secret, 604_800, 1_700_000_000, |_sid, _created| false)
            .unwrap();
        assert_eq!(report.verified.len(), 1, "row should be re-attested");
        assert_eq!(report.verified[0], stale_row_id, "must be the SAME row id");

        let count_after: i64 = conn
            .query_row("SELECT COUNT(*) FROM genesis_certificates", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count_before, count_after, "row count must be unchanged");

        let status: String = conn
            .query_row(
                "SELECT status FROM genesis_certificates WHERE id = ?1",
                params![stale_row_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, "verified", "status must flip to verified");

        let sig: Vec<u8> = conn
            .query_row(
                "SELECT node_signature FROM genesis_certificates WHERE id = ?1",
                params![stale_row_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!sig.is_empty() && !sig.iter().all(|b| *b == 0), "signature must be real");

        // Verify the signature over the canonical payload.
        let row = conn
            .query_row(
                "SELECT system_id, genome, nonce, node_pubkey, created_at FROM genesis_certificates WHERE id = ?1",
                params![stale_row_id],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, Vec<u8>>(3)?,
                        row.get::<_, i64>(4)?,
                    ))
                },
            )
            .unwrap();
        let payload = genesis_certificate_payload(row.0, &row.1, &row.2, &row.3, row.4);
        assert!(
            crate::crypto::verify(&pubkey_from_secret(&secret), GENESIS_CERT_DOMAIN, &payload, &sig),
            "signature must verify against the canonical payload"
        );
    }

    // -------------------------------------------------------------------------
    // TC-80-037h: structural check — no quarantine or side table exists for
    // stale rows.  Stale rows live in the same table as verified rows.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_037h_no_quarantine_table() {
        let (_tmp, conn) = temp_db();
        let mut stmt = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap();
        let tables: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();

        for name in &tables {
            let lower = name.to_lowercase();
            assert!(
                !lower.contains("quarantine")
                    && !lower.contains("stale")
                    && !lower.contains("unverified")
                    && !lower.contains("holding"),
                "found suspicious table name: {name}"
            );
        }

        // Prove the schema stores both verified and unverified-stale rows in
        // genesis_certificates by inserting one of each and reading them back.
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let stale_system_id = insert_system(&conn, "quarantine-check-sys");
        let verified_system_id = insert_system(&conn, "quarantine-check-verified");
        let stale_id = insert_genesis_certificate(
            &conn,
            stale_system_id,
            &pubkey,
            None,
            1_700_000_000,
            "unverified-stale",
        );
        let payload = genesis_certificate_payload(
            verified_system_id,
            &[5u8; 128],
            &[6u8; 16],
            &pubkey,
            1_700_000_000,
        );
        let sig = sign(&secret, GENESIS_CERT_DOMAIN, &payload);
        let verified_id = insert_genesis_certificate(
            &conn,
            verified_system_id,
            &pubkey,
            Some(&sig),
            1_700_000_000,
            "verified",
        );

        let statuses: Vec<String> = conn
            .prepare("SELECT status FROM genesis_certificates WHERE id IN (?1, ?2)")
            .unwrap()
            .query_map(params![stale_id, verified_id], |row| row.get(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        assert!(statuses.contains(&"unverified-stale".to_string()));
        assert!(statuses.contains(&"verified".to_string()));
    }

    // -------------------------------------------------------------------------
    // TC-80-037g: sentinel/all-zero signature on a verified row is rejected
    // or flagged, never silently accepted.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_037g_sentinel_signature_rejected() {
        let (_tmp, conn) = temp_db();
        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let system_id = insert_system(&conn, "sentinel-sys");
        let zero_sig = vec![0u8; 64];

        // A status='verified' row with an all-zero signature should be caught
        // as sentinel and re-attested (or, if unreachable, marked stale).
        insert_genesis_certificate(&conn, system_id, &pubkey, Some(&zero_sig), 1_700_000_000, "verified");

        let report = run_re_attestation_pass(&conn, &secret, 604_800, 1_700_000_000, |_sid, _created| false).unwrap();
        assert_eq!(report.verified.len(), 1, "sentinel signature row must be re-signed");

        let sig: Vec<u8> = conn
            .query_row(
                "SELECT node_signature FROM genesis_certificates WHERE system_id = ?1",
                params![system_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(!is_sentinel_signature(&sig), "re-signed certificate must not be a sentinel");
    }

    // -------------------------------------------------------------------------
    // TC-80-037i: adding the CHECK constraint to an existing DB does not break
    // pre-existing verified rows that already have valid signatures.
    // -------------------------------------------------------------------------
    #[test]
    fn tc_80_037i_existing_verified_rows_survive_check_migration() {
        use crate::storage::migrate::{migrate_with_migrations, MIGRATIONS};

        let (tmp, mut conn) = temp_db();
        let db_path = tmp.path().join("test.db");

        // Roll back to v4 (status column exists, no CHECK constraint yet).
        conn.execute("DELETE FROM schema_migrations WHERE version >= 5", []).unwrap();
        conn.pragma_update(None, "user_version", 4).unwrap();

        let secret = make_secret();
        let pubkey = pubkey_from_secret(&secret);
        let system_id = insert_system(&conn, "preverified-sys");
        let payload = genesis_certificate_payload(system_id, &[5u8; 128], &[6u8; 16], &pubkey, 1_700_000_000);
        let sig = sign(&secret, GENESIS_CERT_DOMAIN, &payload);
        insert_genesis_certificate(&conn, system_id, &pubkey, Some(&sig), 1_700_000_000, "verified");

        let count_before: i64 = conn
            .query_row("SELECT COUNT(*) FROM genesis_certificates", [], |row| row.get(0))
            .unwrap();

        // Apply the CHECK-constraint migration (v4 -> v5).
        migrate_with_migrations(&mut conn, db_path.to_str().unwrap(), &MIGRATIONS[4..5]).unwrap();

        let count_after: i64 = conn
            .query_row("SELECT COUNT(*) FROM genesis_certificates", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count_before, count_after, "migration must not drop rows");

        let status: String = conn
            .query_row(
                "SELECT status FROM genesis_certificates WHERE system_id = ?1",
                params![system_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(status, "verified");
    }

    // =========================================================================
    // #112 A2 attestation tests (SE run #1662, Chunk 2) — TC-112-013
    // (genesis-cert domain), TC-112-016(d) (2-signer round-trip), TC-112-019
    // (wrong/mixed-domain certificate rejection).
    // =========================================================================

    // TC-112-013 (attestation leg): the genesis certificate signing domain
    // is exactly "starbitrage/genesis_certificate".
    #[test]
    fn tc_112_013_genesis_cert_domain_constant() {
        // Derivation (A2 Option 2A): exact value from the ruling; pinned via
        // the source because GENESIS_CERT_DOMAIN is module-private.
        assert!(
            include_str!("attestation.rs")
                .contains("const GENESIS_CERT_DOMAIN: &str = \"starbitrage/genesis_certificate\";"),
            "GENESIS_CERT_DOMAIN must be exactly \"starbitrage/genesis_certificate\""
        );
    }

    // TC-112-016(d) (#112 A2): a 2-signer genesis certificate round-trips
    // cleanly under the starbitrage/genesis_certificate domain — both
    // signers' signatures verify against the canonical payload.
    #[test]
    fn tc_112_016_two_signer_genesis_certificate_round_trip() {
        // Derivation (TC-112-016 d): fresh Ed25519 keypairs for two genesis
        // certificate signers over one canonical system payload.
        let secret_a = make_secret();
        let secret_b = make_secret();
        let pubkey_a = pubkey_from_secret(&secret_a);
        // Derivation: system_id is payload data only — no DB needed for the
        // sign/verify round-trip; 42 is a non-identity fixture value.
        let system_id = 42i64;
        let genome = [7u8; 128];
        let nonce = [8u8; 16];
        let created_at = 1_700_000_000i64;

        let payload_a =
            genesis_certificate_payload(system_id, &genome, &nonce, &pubkey_a, created_at);
        let sig_a = sign(&secret_a, GENESIS_CERT_DOMAIN, &payload_a);

        let pubkey_b = pubkey_from_secret(&secret_b);
        let payload_b =
            genesis_certificate_payload(system_id, &genome, &nonce, &pubkey_b, created_at);
        let sig_b = sign(&secret_b, GENESIS_CERT_DOMAIN, &payload_b);

        // Both signatures verify against their own canonical payload.
        assert!(
            crate::crypto::verify(&pubkey_a, GENESIS_CERT_DOMAIN, &payload_a, &sig_a),
            "signer A must verify under starbitrage/genesis_certificate"
        );
        assert!(
            crate::crypto::verify(&pubkey_b, GENESIS_CERT_DOMAIN, &payload_b, &sig_b),
            "signer B must verify under starbitrage/genesis_certificate"
        );
    }

    // TC-112-019 (#112 A2, [ADV]): genesis certificate verification rejects
    // both the all-wrong-domain and the mixed-domain 2-signer certificates
    // (valid_sig_count < 2).
    #[test]
    fn tc_112_019_genesis_cert_wrong_and_mixed_domains_rejected() {
        // Derivation (TC-112-019, re-baselined #120 3A): signer 1 under
        // starbitrage/genesis_certificate, signer 2 under a distinct
        // non-production genesis-certificate domain, over one canonical
        // payload.
        let secret_1 = make_secret();
        let secret_2 = make_secret();
        let pubkey_1 = pubkey_from_secret(&secret_1);
        let pubkey_2 = pubkey_from_secret(&secret_2);
        // Derivation: system_id is payload data only; 43 is a non-identity
        // fixture value distinct from the 016 test.
        let system_id = 43i64;
        let genome = [9u8; 128];
        let nonce = [10u8; 16];
        let created_at = 1_700_000_000i64;
        let payload =
            genesis_certificate_payload(system_id, &genome, &nonce, &pubkey_1, created_at);

        let other_domain = "other-protocol/genesis_certificate";

        // Mixed certificate: signer 1 starbitrage-domain (valid), signer 2
        // wrong-domain (invalid).  valid_sig_count = 1 < 2 -> reject.
        let sig_1_modern = sign(&secret_1, GENESIS_CERT_DOMAIN, &payload);
        let sig_2_other = sign(&secret_2, other_domain, &payload);
        let valid_count = [
            crate::crypto::verify(&pubkey_1, GENESIS_CERT_DOMAIN, &payload, &sig_1_modern),
            crate::crypto::verify(&pubkey_2, GENESIS_CERT_DOMAIN, &payload, &sig_2_other),
        ]
        .iter()
        .filter(|v| **v)
        .count();
        assert_eq!(
            valid_count, 1,
            "mixed-domain certificate must count exactly 1 valid signature"
        );
        assert!(
            valid_count < 2,
            "mixed-domain certificate must be rejected (< 2 valid signatures)"
        );

        // All-wrong-domain certificate: both signatures under the
        // non-production domain.
        let sig_1_other = sign(&secret_1, other_domain, &payload);
        let valid_count_all_other = [
            crate::crypto::verify(&pubkey_1, GENESIS_CERT_DOMAIN, &payload, &sig_1_other),
            crate::crypto::verify(&pubkey_2, GENESIS_CERT_DOMAIN, &payload, &sig_2_other),
        ]
        .iter()
        .filter(|v| **v)
        .count();
        assert_eq!(
            valid_count_all_other, 0,
            "all-wrong-domain certificate must count ZERO valid signatures"
        );
        assert!(
            valid_count_all_other < 2,
            "all-wrong-domain certificate must be rejected (< 2 valid signatures)"
        );
    }
}
