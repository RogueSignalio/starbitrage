//! SQLite schema migration machinery.
//!
//! Provides versioned, ordered, transactional forward-migrations with a
//! pre-migration online backup using SQLite's backup API.  Backups follow the
//! existing config-migration `.pre-<version>` naming convention.
//!
//! The authoritative schema version is `PRAGMA user_version`.  A companion
//! `schema_migrations` audit table records each applied migration for
//! observability and testability.

use anyhow::{Context, Result};
use rusqlite::{backup::Backup, Connection, Result as SqlResult, Transaction};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{error, info};

/// Current schema version.  Bump this whenever a new migration is appended to
/// `MIGRATIONS`.
///
/// v7 (issue #16): additive `discovered_systems` galaxy-map catalog.
/// v8 (issues #30/#32/#33): additive `discovered_systems` columns that
/// preserve the signed galaxy-announcement fields (`origin_created_at`,
/// `origin_is_live_ceremony`) and carry the liveness probe timestamp
/// (`last_probed_at`) for the 3-state on-demand liveness model.
pub const CURRENT_SCHEMA_VERSION: i32 = 8;

/// Description of one schema migration step.
#[derive(Debug, Clone)]
pub struct Migration {
    /// Version the DB must be at before this migration runs.
    pub from_version: i32,
    /// Version the DB will be at after this migration runs.
    pub to_version: i32,
    /// Human-readable name, used in error messages and audit rows.
    pub name: &'static str,
    /// Work performed inside the migration transaction.
    pub apply: fn(&Transaction) -> SqlResult<()>,
}

/// Ordered list of all schema migrations.  Steps must be contiguous and sorted
/// by `to_version`.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        from_version: 0,
        to_version: 1,
        name: "add schema version tracking",
        apply: migrate_v0_to_v1,
    },
    Migration {
        from_version: 1,
        to_version: 2,
        name: "add migration details column",
        apply: migrate_v1_to_v2,
    },
    Migration {
        from_version: 2,
        to_version: 3,
        name: "add migration applied_at index",
        apply: migrate_v2_to_v3,
    },
    Migration {
        from_version: 3,
        to_version: 4,
        name: "add genesis certificate attestation status",
        apply: migrate_v3_to_v4,
    },
    Migration {
        from_version: 4,
        to_version: 5,
        name: "enforce genesis certificate signature check constraint",
        apply: migrate_v4_to_v5,
    },
    Migration {
        from_version: 5,
        to_version: 6,
        name: "add sighting ledger",
        apply: migrate_v5_to_v6,
    },
    Migration {
        from_version: 6,
        to_version: 7,
        name: "add discovered systems catalog",
        apply: migrate_v6_to_v7,
    },
    Migration {
        from_version: 7,
        to_version: 8,
        name: "preserve signed galaxy announcement fields and liveness probe timestamp",
        apply: migrate_v7_to_v8,
    },
];

/// Initialise a new database or migrate an existing one to the current schema
/// version.
///
/// * Fresh (empty) databases are created at `CURRENT_SCHEMA_VERSION` directly,
///   without replaying historical migrations.
/// * Existing databases have pending migrations applied transactionally, with
///   an online backup taken before each migration step.
pub fn init_or_migrate_db(conn: &mut Connection, db_path: &str) -> Result<()> {
    let current_version: i32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .context("failed to read schema version")?;

    if current_version == 0 && is_fresh_db(conn).context("failed to inspect database")? {
        info!("Fresh database detected; creating current schema directly");
        create_fresh_schema(conn).context("failed to create fresh schema")?;
    } else {
        migrate_with_migrations(conn, db_path, MIGRATIONS).context("database migration failed")?;
    }

    Ok(())
}

/// Apply the configured migrations to `conn`, taking an online backup before
/// each step.  Idempotent: steps whose `to_version` is already reached are
/// skipped.
pub fn migrate_db(conn: &mut Connection, db_path: &str) -> Result<()> {
    migrate_with_migrations(conn, db_path, MIGRATIONS)
}

/// Apply an arbitrary slice of migrations.  Exposed for tests that need to
/// inject failing or custom migrations.
pub fn migrate_with_migrations(
    conn: &mut Connection,
    db_path: &str,
    migrations: &[Migration],
) -> Result<()> {
    let mut current_version: i32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .context("failed to read schema version")?;

    for migration in migrations {
        if current_version >= migration.to_version {
            continue;
        }

        if current_version != migration.from_version {
            anyhow::bail!(
                "migration {} ({} -> {}) cannot run: database is at version {}, expected {}",
                migration.name,
                migration.from_version,
                migration.to_version,
                current_version,
                migration.from_version
            );
        }

        // Backup BEFORE opening the migration transaction.
        let backup_path = backup_database(conn, db_path, migration.from_version)
            .with_context(|| {
                format!(
                    "backup failed before migration {} ({} -> {}); migration aborted",
                    migration.name, migration.from_version, migration.to_version
                )
            })?;

        info!(
            path = %backup_path.display(),
            "Database backup created before migration {} ({} -> {})",
            migration.name,
            migration.from_version,
            migration.to_version
        );

        let tx = conn
            .transaction()
            .with_context(|| format!("failed to begin transaction for migration {}", migration.name))?;

        if let Err(e) = (migration.apply)(&tx) {
            error!(
                error = %e,
                migration = migration.name,
                "Migration step failed; rolling back"
            );
            // Transaction is rolled back automatically on drop.
            return Err(anyhow::Error::new(e).context(format!(
                "migration {} ({} -> {}) failed",
                migration.name, migration.from_version, migration.to_version
            )));
        }

        tx.pragma_update(None, "user_version", migration.to_version)
            .with_context(|| format!("failed to bump user_version to {}", migration.to_version))?;

        tx.commit().with_context(|| {
            format!(
                "failed to commit migration {} ({} -> {})",
                migration.name, migration.from_version, migration.to_version
            )
        })?;

        current_version = migration.to_version;
    }

    Ok(())
}

/// Create a backup of `db_path` using SQLite's online backup API.
///
/// The backup is named `{db_path}.pre-v{from_version}` to match the existing
/// `config.toml.pre-<version>` precedent.  Permissions are copied from the
/// source file and never widened.
///
/// Returns the path to the created backup.
pub fn backup_database(
    src_conn: &Connection,
    db_path: &str,
    from_version: i32,
) -> Result<PathBuf> {
    let src_path = Path::new(db_path);
    let backup_path = src_path.with_extension(format!("db.pre-v{}", from_version));

    if backup_path.exists() {
        anyhow::bail!(
            "backup already exists at {} — refusing to overwrite",
            backup_path.display()
        );
    }

    // Copy permissions from the source file before it is mutated.
    #[cfg(unix)]
    let src_mode = fs::metadata(src_path)
        .with_context(|| format!("failed to read metadata for {}", src_path.display()))?
        .permissions()
        .mode();

    {
        let mut dst_conn = Connection::open(&backup_path)
            .with_context(|| format!("failed to open backup database {}", backup_path.display()))?;

        let backup = Backup::new(src_conn, &mut dst_conn)
            .with_context(|| "failed to initialise SQLite online backup")?;

        backup
            .run_to_completion(100, std::time::Duration::from_millis(100), None)
            .with_context(|| "SQLite online backup failed")?;
    }

    #[cfg(unix)]
    {
        let mut perms = fs::metadata(&backup_path)
            .with_context(|| format!("failed to read backup metadata {}", backup_path.display()))?
            .permissions();
        perms.set_mode(src_mode);
        fs::set_permissions(&backup_path, perms)
            .with_context(|| format!("failed to set permissions on {}", backup_path.display()))?;
    }

    Ok(backup_path)
}

/// Create the full current schema on a fresh database and set
/// `PRAGMA user_version = CURRENT_SCHEMA_VERSION`.
pub fn create_fresh_schema(conn: &mut Connection) -> Result<()> {
    let tx = conn
        .transaction()
        .context("failed to begin transaction for fresh schema creation")?;

    create_baseline_schema(&tx).context("failed to create baseline schema")?;
    // WHY replay the v1/v2/v3 audit-table statement sequence instead of a
    // single 4-column CREATE (SE #1715, TC-030-001): SQLite stores
    // `sqlite_master.sql` from the issued statement but REWRITES it (via
    // its own parse-tree regeneration) after every
    // `ALTER TABLE .. ADD COLUMN`.  A hand-written 4-column CREATE for
    // `schema_migrations` therefore stores DIFFERENT bytes than the v1
    // 3-column CREATE followed by the `details` ALTER — and a fresh v8
    // database would no longer be bit-for-bit identical to a migrated
    // v7 -> v8 database.  Issuing the exact same statement sequence as
    // the migration path keeps both byte-identical.
    create_schema_migrations_v1_table(&tx)
        .context("failed to create schema_migrations audit schema")?;
    add_schema_migrations_details_column(&tx)
        .context("failed to add schema_migrations details column")?;
    create_schema_migrations_applied_at_index(&tx)
        .context("failed to add schema_migrations applied_at index")?;
    create_sighting_ledger_schema(&tx).context("failed to create sighting-ledger schema")?;
    create_discovered_systems_schema(&tx).context("failed to create discovered-systems schema")?;

    // v8 (issues #30/#32/#33): the SAME helper the v7 -> v8 migration runs —
    // fresh databases and migrated databases must end up with identical
    // `discovered_systems` DDL (TC-030-001 bit-for-bit parity).
    apply_discovered_systems_v8_columns(&tx)
        .context("failed to add discovered-systems v8 columns")?;

    // Bring the genesis_certificates table to its current shape (status column
    // + CHECK constraint) using the same upgrade steps as the migration path.
    migrate_v3_to_v4(&tx).context("failed to add genesis certificate status column")?;
    migrate_v4_to_v5(&tx).context("failed to add genesis certificate check constraint")?;

    tx.pragma_update(None, "user_version", CURRENT_SCHEMA_VERSION)
        .context("failed to set user_version")?;

    tx.commit().context("failed to commit fresh schema")?;
    Ok(())
}

/// Baseline game schema.  Kept idempotent so it can be run both on fresh
/// databases and as part of the v0 -> v1 migration for pre-existing databases.
fn create_baseline_schema(tx: &Transaction) -> SqlResult<()> {
    tx.execute_batch(BASELINE_SCHEMA_DDL)?;

    // Seed genesis_state with a single row if it doesn't exist yet.
    tx.execute(
        "INSERT OR IGNORE INTO genesis_state (id, attempt_count, last_attempt_at) VALUES (1, 0, NULL)",
        [],
    )?;

    // Columns added after the original schema creation.  These ALTERs are
    // idempotent because SQLite ignores the error when the column already
    // exists.
    let _ = tx.execute(
        "ALTER TABLE systems ADD COLUMN status TEXT NOT NULL DEFAULT 'fallow'",
        [],
    );
    let _ = tx.execute("ALTER TABLE systems ADD COLUMN homeworld_name TEXT", []);
    let _ = tx.execute("ALTER TABLE systems ADD COLUMN homeworld_orbital_index INTEGER", []);
    let _ = tx.execute("ALTER TABLE systems ADD COLUMN species_name TEXT", []);

    Ok(())
}

/// Sighting-ledger schema (issue #92): durable `(peer_id, system_id,
/// node_pubkey)` records used to detect identity conflicts.
fn create_sighting_ledger_schema(tx: &Transaction) -> SqlResult<()> {
    tx.execute_batch(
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
    )?;
    Ok(())
}

/// The v1-shaped 3-column `schema_migrations` audit table.
///
/// * Purpose: shared VERBATIM by `migrate_v0_to_v1` (migration path) and
///   `create_fresh_schema` (fresh path) so both store byte-identical
///   `sqlite_master.sql` (TC-030-001).  Do NOT "simplify" this into a
///   4-column CREATE — see the WHY comment in `create_fresh_schema`.
/// * Side effects: creates the `schema_migrations` table (idempotent).
fn create_schema_migrations_v1_table(tx: &Transaction) -> SqlResult<()> {
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at INTEGER NOT NULL
        );
        "#,
    )?;
    Ok(())
}

/// Add the `details` audit column (the v1 -> v2 step, without the audit
/// row insert — `migrate_v1_to_v2` records the row; `create_fresh_schema`
/// replays only the DDL).
fn add_schema_migrations_details_column(tx: &Transaction) -> SqlResult<()> {
    tx.execute("ALTER TABLE schema_migrations ADD COLUMN details TEXT", [])?;
    Ok(())
}

/// Create the `applied_at` index (the v2 -> v3 step, without the audit row
/// insert — shared by `migrate_v2_to_v3` and `create_fresh_schema`).
fn create_schema_migrations_applied_at_index(tx: &Transaction) -> SqlResult<()> {
    tx.execute(
        "CREATE INDEX IF NOT EXISTS idx_schema_migrations_applied_at ON schema_migrations(applied_at)",
        [],
    )?;
    Ok(())
}

/// v0 -> v1: ensure baseline schema is present and add the migration audit
/// table.
fn migrate_v0_to_v1(tx: &Transaction) -> SqlResult<()> {
    create_baseline_schema(tx)?;

    create_schema_migrations_v1_table(tx)?;

    let now = now_secs();
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, ?3)",
        rusqlite::params![1i32, "add schema version tracking", now],
    )?;

    Ok(())
}

/// v1 -> v2: add the `details` column to the audit table.
fn migrate_v1_to_v2(tx: &Transaction) -> SqlResult<()> {
    add_schema_migrations_details_column(tx)?;

    let now = now_secs();
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, details) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            2i32,
            "add migration details column",
            now,
            "tracks extra migration metadata",
        ],
    )?;

    Ok(())
}

/// v2 -> v3: add an index on `schema_migrations.applied_at`.
fn migrate_v2_to_v3(tx: &Transaction) -> SqlResult<()> {
    create_schema_migrations_applied_at_index(tx)?;

    let now = now_secs();
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, details) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            3i32,
            "add migration applied_at index",
            now,
            "speeds audit queries",
        ],
    )?;

    Ok(())
}

/// v3 -> v4: add the attestation `status` column to `genesis_certificates`.
///
/// The column is an enum (`verified` / `unverified-stale`) with a safe default.
/// The DB-level CHECK constraint that couples `status='verified'` to a
/// non-NULL `node_signature` is added in the v4 -> v5 rebuild migration.
fn migrate_v3_to_v4(tx: &Transaction) -> SqlResult<()> {
    tx.execute(
        "ALTER TABLE genesis_certificates ADD COLUMN status TEXT NOT NULL DEFAULT 'unverified-stale'",
        [],
    )?;

    let now = now_secs();
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, details) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            4i32,
            "add genesis certificate attestation status",
            now,
            "nullable attestation + status enum per issue #80/#83 ruling",
        ],
    )?;

    Ok(())
}

/// v4 -> v5: rebuild `genesis_certificates` with the CHECK constraint
/// `status = 'verified' ⇒ node_signature IS NOT NULL`.
///
/// SQLite cannot add a CHECK constraint to an existing table, so we use the
/// rename/create/copy/drop pattern.  Because `genesis_providers` has a foreign
/// key referencing `genesis_certificates`, we rebuild both tables in the same
/// step so that all foreign-key references stay consistent.
fn migrate_v4_to_v5(tx: &Transaction) -> SqlResult<()> {
    tx.execute(
        "ALTER TABLE genesis_certificates RENAME TO genesis_certificates_old",
        [],
    )?;
    tx.execute(
        "ALTER TABLE genesis_providers RENAME TO genesis_providers_old",
        [],
    )?;

    // Indexes follow the renamed tables; drop them so we can recreate them on
    // the rebuilt tables.
    tx.execute("DROP INDEX IF EXISTS idx_genesis_cert_system", [])?;
    tx.execute("DROP INDEX IF EXISTS idx_genesis_providers_cert", [])?;

    tx.execute_batch(
        r#"
        CREATE TABLE genesis_certificates (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            system_id INTEGER NOT NULL,
            genome BLOB NOT NULL,
            nonce BLOB NOT NULL,
            node_pubkey BLOB NOT NULL,
            node_signature BLOB,
            cert_strength TEXT NOT NULL DEFAULT 'invalid',
            created_at INTEGER NOT NULL,
            status TEXT NOT NULL DEFAULT 'unverified-stale' CHECK (status IN ('verified', 'unverified-stale')),
            CONSTRAINT chk_genesis_cert_signature CHECK ((status != 'verified') OR (node_signature IS NOT NULL)),
            FOREIGN KEY (system_id) REFERENCES systems(id) ON DELETE CASCADE
        );

        CREATE UNIQUE INDEX idx_genesis_cert_system ON genesis_certificates(system_id);

        CREATE TABLE genesis_providers (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            certificate_id INTEGER NOT NULL,
            provider_pubkey BLOB NOT NULL,
            provider_index INTEGER NOT NULL,
            genome_hash BLOB NOT NULL,
            verification_signature BLOB,
            verified_at INTEGER,
            FOREIGN KEY (certificate_id) REFERENCES genesis_certificates(id) ON DELETE CASCADE
        );

        CREATE INDEX idx_genesis_providers_cert ON genesis_providers(certificate_id);
        "#,
    )?;

    tx.execute(
        "INSERT INTO genesis_certificates \
         (id, system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status) \
         SELECT id, system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status \
         FROM genesis_certificates_old",
        [],
    )?;

    tx.execute(
        "INSERT INTO genesis_providers \
         (id, certificate_id, provider_pubkey, provider_index, genome_hash, verification_signature, verified_at) \
         SELECT id, certificate_id, provider_pubkey, provider_index, genome_hash, verification_signature, verified_at \
         FROM genesis_providers_old",
        [],
    )?;

    // Preserve sqlite_sequence for AUTOINCREMENT semantics.
    tx.execute(
        "INSERT OR REPLACE INTO sqlite_sequence (name, seq) \
         SELECT 'genesis_certificates', COALESCE(MAX(id), 0) FROM genesis_certificates",
        [],
    )?;
    tx.execute(
        "INSERT OR REPLACE INTO sqlite_sequence (name, seq) \
         SELECT 'genesis_providers', COALESCE(MAX(id), 0) FROM genesis_providers",
        [],
    )?;

    tx.execute("DROP TABLE genesis_providers_old", [])?;
    tx.execute("DROP TABLE genesis_certificates_old", [])?;

    let now = now_secs();
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, details) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            5i32,
            "enforce genesis certificate signature check constraint",
            now,
            "status='verified' requires node_signature IS NOT NULL",
        ],
    )?;

    Ok(())
}

/// v5 -> v6: add the sighting-ledger table and its indexes.
fn migrate_v5_to_v6(tx: &Transaction) -> SqlResult<()> {
    create_sighting_ledger_schema(tx)?;

    let now = now_secs();
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, details) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            6i32,
            "add sighting ledger",
            now,
            "durable peer_id/system_id/node_pubkey sightings per issue #92",
        ],
    )?;

    Ok(())
}

/// v6 -> v7 (issue #16 / AC3): add the `discovered_systems` galaxy-map
/// catalog — the local cache of cryptographically verified committed star
/// systems learned over `/starbitrage/galaxy`.
///
/// The table is purely additive: no existing v6 table or column changes.
/// `system_id` is the deterministic global identifier
/// `hex(SHA-256(star_genome || genesis_pubkey))[0..32]` (16 bytes → 32
/// lowercase hex chars), immune to local SQLite AUTOINCREMENT collisions
/// across nodes.  The CHECK constraint admits only committed statuses —
/// `candidate` and `discarded` systems are never gossiped (Ruling 4A) and
/// are rejected at the storage layer as defense in depth.
fn migrate_v6_to_v7(tx: &Transaction) -> SqlResult<()> {
    create_discovered_systems_schema(tx)?;

    let now = now_secs();
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, details) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            7i32,
            "add discovered systems catalog",
            now,
            "verified galaxy-map systems per issue #16 / AC3 (Ruling 4A)",
        ],
    )?;

    Ok(())
}

/// `discovered_systems` schema (v7, issue #16).  Kept idempotent
/// (`CREATE TABLE IF NOT EXISTS`) so it can run on fresh databases and in
/// the v6 -> v7 migration alike.
fn create_discovered_systems_schema(tx: &Transaction) -> SqlResult<()> {
    tx.execute_batch(DISCOVERED_SYSTEMS_DDL)?;
    Ok(())
}

/// v7 -> v8 (issues #30/#32/#33, SE Run #1715): additive `discovered_systems`
/// columns that preserve the signed galaxy-announcement fields across
/// `SyncCatalog` round-trips and carry the 3-state liveness model.
///
/// * Side effects: runs [`apply_discovered_systems_v8_columns`] (the SAME
///   helper `create_fresh_schema` uses, keeping fresh v8 and migrated
///   v7 -> v8 databases bit-for-bit identical — TC-030-001), then inserts
///   the version-8 audit row.
fn migrate_v7_to_v8(tx: &Transaction) -> SqlResult<()> {
    apply_discovered_systems_v8_columns(tx)?;

    let now = now_secs();
    tx.execute(
        "INSERT INTO schema_migrations (version, name, applied_at, details) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![
            8i32,
            "preserve signed galaxy announcement fields and liveness probe timestamp",
            now,
            "additive discovered_systems columns per issues #30/#32/#33 (SE Run #1715)",
        ],
    )?;

    Ok(())
}

/// Add the v8 `discovered_systems` columns and backfill pre-v8 rows.
///
/// * Purpose: the single source of the v8 column DDL, invoked by BOTH
///   `create_fresh_schema` (fresh databases) and `migrate_v7_to_v8`
///   (upgrading databases) so the resulting `sqlite_master.sql` is
///   bit-for-bit identical either way (TC-030-001 outcome 3).
/// * Inputs: an open transaction over a database whose
///   `discovered_systems` table exists at the v7 shape (25 columns).
/// * Side effects:
///   1. `origin_created_at INTEGER NOT NULL DEFAULT 0` — the announcement's
///      signed genesis commit time, preserved verbatim so
///      `catalog_announcements()` can rebuild signature-valid
///      announcements (issue #30).
///   2. `origin_is_live_ceremony INTEGER NOT NULL DEFAULT 0 CHECK (IN (0,1))`
///      — the announcement's signed live-ceremony flag (issue #30).
///   3. `last_probed_at INTEGER` — Unix milliseconds of the most recent
///      liveness probe; `NULL` means never probed (the 3-state `None`
///      epistemic state, issue #33).
///   4. Backfill `origin_created_at` from `announce_timestamp` for pre-v8
///      rows (the best available proxy for the original commit time;
///      stale rows are re-signed and healed at startup by
///      `local_committed_announcements`).  Rows with
///      `announce_timestamp = 0` keep the boundary value 0 (TC-030-002
///      Row C).
///   5. Backfill `last_probed_at` from `last_seen_online_at` — a pre-v8
///      row that was ever seen online HAS been probed, so it lands in the
///      `Some(true)` liveness state instead of the unprobed `None` state
///      (TC-030-002 Row A).
fn apply_discovered_systems_v8_columns(tx: &Transaction) -> SqlResult<()> {
    tx.execute(
        "ALTER TABLE discovered_systems ADD COLUMN origin_created_at INTEGER NOT NULL DEFAULT 0",
        [],
    )?;
    tx.execute(
        "ALTER TABLE discovered_systems ADD COLUMN origin_is_live_ceremony INTEGER NOT NULL DEFAULT 0 CHECK (origin_is_live_ceremony IN (0, 1))",
        [],
    )?;
    tx.execute(
        "ALTER TABLE discovered_systems ADD COLUMN last_probed_at INTEGER",
        [],
    )?;
    tx.execute(
        "UPDATE discovered_systems SET origin_created_at = announce_timestamp WHERE origin_created_at = 0",
        [],
    )?;
    tx.execute(
        "UPDATE discovered_systems SET last_probed_at = last_seen_online_at WHERE last_seen_online_at IS NOT NULL AND last_probed_at IS NULL",
        [],
    )?;
    Ok(())
}

/// Return `true` if the database has no tables yet.
fn is_fresh_db(conn: &Connection) -> SqlResult<bool> {
    let count: i32 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table'",
        [],
        |row| row.get(0),
    )?;
    Ok(count == 0)
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

const BASELINE_SCHEMA_DDL: &str = r#"
    CREATE TABLE IF NOT EXISTS systems (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL UNIQUE,
        star_genome BLOB NOT NULL,
        entropy_pool BLOB NOT NULL,
        node_pubkey BLOB NOT NULL,
        nonce BLOB NOT NULL,
        spectral_class TEXT,
        orbital_slots INTEGER,
        metallicity REAL,
        x REAL,
        y REAL,
        z REAL,
        status TEXT NOT NULL DEFAULT 'fallow'
    );

    CREATE TABLE IF NOT EXISTS planets (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        system_id INTEGER NOT NULL,
        orbital_index INTEGER NOT NULL,
        raw_genome BLOB NOT NULL,
        body_type INTEGER,
        orbital_radius_au REAL,
        surface_temp_avg REAL,
        habitability_score INTEGER,
        FOREIGN KEY (system_id) REFERENCES systems(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS moons (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        planet_id INTEGER NOT NULL,
        orbital_index INTEGER NOT NULL,
        raw_genome BLOB NOT NULL,
        mass_earth REAL,
        surface_temp_avg REAL,
        FOREIGN KEY (planet_id) REFERENCES planets(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS elements (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        body_id INTEGER NOT NULL,
        body_type TEXT NOT NULL,
        element_id INTEGER NOT NULL,
        present INTEGER,
        abundance INTEGER,
        accessibility INTEGER,
        isotope_variant INTEGER,
        state TEXT
    );

    CREATE TABLE IF NOT EXISTS genesis_state (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        attempt_count INTEGER NOT NULL DEFAULT 0,
        last_attempt_at INTEGER
    );

    -- Phase 4: Genesis certificates (requester side)
    CREATE TABLE IF NOT EXISTS genesis_certificates (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        system_id INTEGER NOT NULL,
        genome BLOB NOT NULL,
        nonce BLOB NOT NULL,
        node_pubkey BLOB NOT NULL,
        node_signature BLOB,
        cert_strength TEXT NOT NULL DEFAULT 'invalid',
        created_at INTEGER NOT NULL,
        FOREIGN KEY (system_id) REFERENCES systems(id) ON DELETE CASCADE
    );

    -- Phase 4: Genesis providers (requester side)
    CREATE TABLE IF NOT EXISTS genesis_providers (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        certificate_id INTEGER NOT NULL,
        provider_pubkey BLOB NOT NULL,
        provider_index INTEGER NOT NULL,
        genome_hash BLOB NOT NULL,
        verification_signature BLOB,
        verified_at INTEGER,
        FOREIGN KEY (certificate_id) REFERENCES genesis_certificates(id) ON DELETE CASCADE
    );

    -- Phase 4: Entropy contributions (provider side)
    CREATE TABLE IF NOT EXISTS entropy_contributions (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        genesis_request_id TEXT NOT NULL,
        recipient_pubkey BLOB NOT NULL,
        entropy_provided BLOB NOT NULL,
        commit_hash BLOB NOT NULL,
        provider_index INTEGER,
        genome_hash BLOB,
        verification_issued INTEGER NOT NULL DEFAULT 0,
        my_pubkey BLOB NOT NULL,
        my_signature BLOB,
        created_at INTEGER NOT NULL
    );

    CREATE UNIQUE INDEX IF NOT EXISTS idx_genesis_cert_system
        ON genesis_certificates(system_id);
    CREATE INDEX IF NOT EXISTS idx_genesis_providers_cert
        ON genesis_providers(certificate_id);
    CREATE UNIQUE INDEX IF NOT EXISTS idx_entropy_contrib_request
        ON entropy_contributions(genesis_request_id);

    CREATE INDEX IF NOT EXISTS idx_systems_name ON systems(name);
    CREATE INDEX IF NOT EXISTS idx_planets_system ON planets(system_id);
    CREATE INDEX IF NOT EXISTS idx_moons_planet ON moons(planet_id);
"#;

/// `discovered_systems` DDL (base v7 shape, issue #16 / AC3; the v8
/// additive columns land via [`apply_discovered_systems_v8_columns`] —
/// they are intentionally NOT in this CREATE so the fresh and migration
/// paths share one DDL source).
///
/// Column semantics per SE Run #1692 Step 2 §2.3:
/// * `system_id` — 32-char lowercase hex: `SHA-256(star_genome ||
///   genesis_pubkey)` truncated to 16 bytes (§2.2 canonical global id).
/// * `certificate_json` — canonical JSON of the verified
///   `GenesisCertificate` or `SeedPreimageProof` carried by the announcement.
/// * `provider_pubkeys_json` — JSON array of hex 32-byte provider pubkeys
///   (resolved against `host_node_pubkey` for the genesis ceremony beams).
/// * `announce_timestamp` — signed Unix seconds; the monotonic replay guard
///   for per-system_id upserts (TC-016-015).
/// * `announce_signature` — 64-byte Ed25519 signature under the
///   `"starbitrage/galaxy_announce"` domain (see `daemon::galaxy`).
const DISCOVERED_SYSTEMS_DDL: &str = r#"
    CREATE TABLE IF NOT EXISTS discovered_systems (
        system_id               TEXT PRIMARY KEY,          -- 32-char lowercase hex: SHA-256(star_genome || genesis_pubkey)[0..16]
        name                    TEXT NOT NULL,
        status                  TEXT NOT NULL CHECK (status IN ('homestar', 'fallow', 'galactic_seed')),
        host_peer_id            TEXT NOT NULL,             -- libp2p PeerId hosting the system
        host_node_pubkey        BLOB NOT NULL,             -- 32-byte Ed25519 identity pubkey of hosting node
        genesis_pubkey          BLOB NOT NULL,             -- 32-byte Ed25519 pubkey used in star_genome / coordinates
        star_genome             BLOB NOT NULL,             -- 128-byte raw star genome
        spectral_class          TEXT NOT NULL,
        orbital_slots           INTEGER NOT NULL,
        metallicity             REAL NOT NULL,
        x                       REAL NOT NULL,
        y                       REAL NOT NULL,
        z                       REAL NOT NULL,
        arm_index               INTEGER NOT NULL,
        galactic_radius         REAL NOT NULL,
        homeworld_name          TEXT,
        homeworld_orbital_index INTEGER,
        species_name            TEXT,
        cert_strength           TEXT NOT NULL,             -- 'weak' | 'provisional' | 'verified' | 'fully_verified' | 'galactic_seed'
        certificate_json        TEXT NOT NULL,             -- Canonical JSON of verified GenesisCertificate / SeedPreimageProof
        provider_pubkeys_json   TEXT NOT NULL,             -- JSON array of hex-encoded 32-byte provider pubkeys (for genesis beams)
        announce_timestamp      INTEGER NOT NULL,          -- Signed Unix seconds (monotonic replay guard per system_id)
        announce_signature      BLOB NOT NULL,             -- 64-byte Ed25519 signature under "starbitrage/galaxy_announce"
        first_discovered_at     INTEGER NOT NULL,
        last_seen_online_at     INTEGER
    );

    CREATE INDEX IF NOT EXISTS idx_discovered_systems_host_peer
        ON discovered_systems(host_peer_id);
    CREATE INDEX IF NOT EXISTS idx_discovered_systems_pubkey
        ON discovered_systems(host_node_pubkey);
    CREATE INDEX IF NOT EXISTS idx_discovered_systems_name
        ON discovered_systems(LOWER(name));
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use tempfile::TempDir;

    fn temp_db_path(tmp: &TempDir, name: &str) -> PathBuf {
        tmp.path().join(name)
    }

    fn open_at_version_0(path: &PathBuf) -> Connection {
        let conn = Connection::open(path).unwrap();
        // Make the DB non-fresh so init_or_migrate_db takes the migration path.
        conn.execute("CREATE TABLE preexisting (id INTEGER)", []).unwrap();
        conn.pragma_update(None, "user_version", 0).unwrap();
        conn
    }

    // TC-83-001: Schema version is tracked and readable.
    #[test]
    fn tc_83_001_schema_version_tracked() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_001.db");
        let mut conn = open_at_version_0(&path);

        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION);
    }

    // TC-83-002: Migrations apply in order, exactly once each.
    #[test]
    fn tc_83_002_migrations_apply_in_order_once() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_002.db");
        let mut conn = open_at_version_0(&path);

        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        // Each migration inserted exactly one audit row.
        // RE-BASELINED (SE Run #1692 Chunk 1, issue #16): 6 -> 7 — the
        // additive v6 -> v7 `discovered_systems` migration adds a 7th row.
        // RE-BASELINED (SE Run #1715 Chunk 1, issues #30/#32/#33): 7 -> 8 —
        // the additive v7 -> v8 migration adds an 8th row.
        let count: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 8);

        // Side effects from each step are present.
        let has_details: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('schema_migrations') WHERE name = 'details'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(has_details, "v1->v2 side effect (details column) missing");

        let has_index: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = 'idx_schema_migrations_applied_at'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(has_index, "v2->v3 side effect (applied_at index) missing");

        // Re-running must be a no-op (idempotent).
        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();
        let count_after: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .unwrap();
        // RE-BASELINED (SE Run #1692 Chunk 1): 6 -> 7; RE-BASELINED (SE Run
        // #1715 Chunk 1): 7 -> 8 (see the count above).
        assert_eq!(count_after, 8, "re-running migration duplicated audit rows");
    }

    // TC-83-004: A failed migration rolls back cleanly.
    #[test]
    fn tc_83_004_failed_migration_rolls_back() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_004.db");
        let mut conn = open_at_version_0(&path);

        fn failing_migration(tx: &Transaction) -> SqlResult<()> {
            tx.execute("CREATE TABLE doomed (id INTEGER PRIMARY KEY)", [])?;
            // This constraint violation forces a rollback.
            tx.execute(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (NULL, 'x', 0)",
                [],
            )?;
            Ok(())
        }

        let migrations = &[Migration {
            from_version: 0,
            to_version: 1,
            name: "deliberately failing migration",
            apply: failing_migration,
        }];

        let err = migrate_with_migrations(&mut conn, path.to_str().unwrap(), migrations)
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("deliberately failing migration"),
            "error should identify the failing migration: {}",
            msg
        );

        // The partially-created table must not exist (transaction rolled back).
        let table_exists: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'doomed'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(!table_exists, "partial migration changes must be rolled back");

        // Version must still be 0.
        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 0);
    }

    // TC-83-007: Re-running migration against an already-current database is a no-op.
    #[test]
    fn tc_83_007_rerun_current_is_noop() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_007.db");
        let mut conn = open_at_version_0(&path);

        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();
        let before: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .unwrap();

        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();
        let after: i32 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations",
                [],
                |row| row.get(0),
            )
            .unwrap();

        assert_eq!(before, after);
    }

    // TC-83-008: A fresh database initializes directly to the current version.
    #[test]
    fn tc_83_008_fresh_db_initializes_to_current_version() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_008.db");

        let mut conn = Connection::open(&path).unwrap();
        create_fresh_schema(&mut conn).unwrap();

        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, CURRENT_SCHEMA_VERSION);

        // Baseline table exists.
        let systems_exists: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'systems'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(systems_exists);
    }

    // TC-83-009: Backup happens BEFORE the migration transaction opens.
    #[test]
    fn tc_83_009_backup_before_migration_transaction() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_009.db");
        let mut conn = open_at_version_0(&path);

        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        let backup_path = path.with_extension("db.pre-v0");
        assert!(backup_path.exists(), "pre-v0 backup should exist");

        // The backup should not contain migration-only side effects because it
        // was taken before the migration transaction.
        let backup_conn = Connection::open(&backup_path).unwrap();
        let audit_exists: bool = backup_conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(
            !audit_exists,
            "backup taken before migration must not contain schema_migrations"
        );
    }

    // TC-83-010: If the backup step fails, the migration does NOT proceed.
    #[test]
    fn tc_83_010_backup_failure_aborts_migration() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_010.db");
        let mut conn = open_at_version_0(&path);

        // Make the parent directory read-only so the backup file cannot be created.
        let parent = path.parent().unwrap();
        let original_perms = fs::metadata(parent).unwrap().permissions();
        let mut readonly = original_perms.clone();
        readonly.set_mode(0o555);
        fs::set_permissions(parent, readonly).unwrap();

        let result = migrate_db(&mut conn, path.to_str().unwrap());

        // Restore permissions so TempDir cleanup works.
        fs::set_permissions(parent, original_perms).unwrap();

        assert!(result.is_err(), "migration should abort when backup fails");

        // Live DB must be untouched.
        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 0, "live DB version must remain unchanged");

        let audit_exists: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(
            !audit_exists,
            "live DB must not be modified when backup fails"
        );
    }

    // TC-83-011: Backup uses SQLite's online backup API, not a naive byte copy,
    // and produces a consistent snapshot even with a hot WAL.
    #[test]
    fn tc_83_011_online_backup_with_hot_wal() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_011.db");

        // Start with a baseline table and WAL mode.
        let conn = Connection::open(&path).unwrap();
        conn.execute("CREATE TABLE preexisting (id INTEGER)", []).unwrap();
        conn.pragma_update(None, "journal_mode", "WAL").unwrap();
        conn.pragma_update(None, "user_version", 0).unwrap();

        // Open a second connection and hold a write transaction.
        let writer = Connection::open(&path).unwrap();
        writer.execute("BEGIN IMMEDIATE", []).unwrap();
        writer.execute("INSERT INTO preexisting (id) VALUES (42)", []).unwrap();

        // Backup while the write transaction is held.
        let backup_path = backup_database(&conn, path.to_str().unwrap(), 0).unwrap();

        // Release the writer.
        writer.execute("ROLLBACK", []).unwrap();
        drop(writer);

        // The backup must open cleanly and be consistent (no torn pages).
        let backup_conn = Connection::open(&backup_path).unwrap();
        backup_conn
            .query_row("SELECT COUNT(*) FROM preexisting", [], |_| Ok(()))
            .unwrap();
    }

    // TC-83-012: Backup file naming follows the `.pre-<version>` convention.
    #[test]
    fn tc_83_012_backup_naming_convention() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_012.db");
        let mut conn = open_at_version_0(&path);

        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        let expected = path.with_extension("db.pre-v0");
        assert!(expected.exists(), "backup should be named {}", expected.display());
    }

    // TC-83-013: Backup file inherits restrictive permissions from the source.
    #[test]
    fn tc_83_013_backup_inherits_permissions() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_013.db");
        let mut conn = open_at_version_0(&path);

        // Set source to restrictive mode.
        let mut perms = fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o600);
        fs::set_permissions(&path, perms).unwrap();

        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        let backup_path = path.with_extension("db.pre-v0");
        let backup_mode = fs::metadata(&backup_path).unwrap().permissions().mode() & 0o777;
        let src_mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            backup_mode, src_mode,
            "backup permissions should match source (0o{:o} vs 0o{:o})",
            backup_mode, src_mode
        );
    }

    // TC-83-015: A created backup is actually restorable.
    #[test]
    fn tc_83_015_backup_is_restorable() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_015.db");
        let mut conn = open_at_version_0(&path);

        // Insert a marker row before migrating.
        conn.execute("INSERT INTO preexisting (id) VALUES (123)", [])
            .unwrap();

        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        let backup_path = path.with_extension("db.pre-v0");
        let backup_conn = Connection::open(&backup_path).unwrap();
        let marker: i32 = backup_conn
            .query_row("SELECT id FROM preexisting", [], |row| row.get(0))
            .unwrap();
        assert_eq!(marker, 123);

        // Backup should not have migration-only schema.
        let audit_exists: bool = backup_conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(!audit_exists);
    }

    // TC-83-016: Interrupted migration leaves DB at prior version (transactional
    // guarantee).  We simulate by running v0->v1 then v1->v2 only.
    #[test]
    fn tc_83_016_interrupted_migration_keeps_prior_version() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_016.db");
        let mut conn = open_at_version_0(&path);

        // Apply only the first migration, simulating an interruption.
        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[0..1]).unwrap();

        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 1);

        // Side effects of later migrations must not be present.
        let has_details: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM pragma_table_info('schema_migrations') WHERE name = 'details'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(!has_details, "v1->v2 side effect should not be present");

        // Resuming applies the remaining migrations cleanly.
        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();
        let final_version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(final_version, CURRENT_SCHEMA_VERSION);
    }

    // TC-83-017: Prior `.pre-<version>` backups are never deleted.
    #[test]
    fn tc_83_017_prior_backups_retained() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_017.db");
        let mut conn = open_at_version_0(&path);

        // Apply migrations one at a time so each step creates its own backup.
        for (i, _) in MIGRATIONS.iter().enumerate() {
            migrate_with_migrations(
                &mut conn,
                path.to_str().unwrap(),
                &MIGRATIONS[i..=i],
            )
            .unwrap();
        }

        let backup_v0 = path.with_extension("db.pre-v0");
        let backup_v1 = path.with_extension("db.pre-v1");
        let backup_v2 = path.with_extension("db.pre-v2");
        assert!(backup_v0.exists(), "pre-v0 backup should be retained");
        assert!(backup_v1.exists(), "pre-v1 backup should be retained");
        assert!(backup_v2.exists(), "pre-v2 backup should be retained");
    }

    // TC-83-014: Backup path is logged at INFO level during migration.
    #[test]
    fn tc_83_014_backup_path_logged_at_info() {
        use std::io::Write;
        use tracing_subscriber::fmt::writer::MakeWriter;

        #[derive(Clone)]
        struct SharedWriter(Arc<Mutex<Vec<u8>>>);

        impl Write for SharedWriter {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        impl<'a> MakeWriter<'a> for SharedWriter {
            type Writer = SharedWriter;
            fn make_writer(&'a self) -> Self::Writer {
                self.clone()
            }
        }

        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_014.db");
        let mut conn = open_at_version_0(&path);

        // Capture INFO (and above) log output for this test without touching
        // the process-global subscriber, so the test remains compatible with
        // other tests that may have installed one.
        let buf = Arc::new(Mutex::new(Vec::<u8>::new()));
        let subscriber = tracing_subscriber::fmt()
            .with_writer(SharedWriter(buf.clone()))
            .with_level(true)
            .with_target(false)
            .with_ansi(false)
            .with_max_level(tracing::Level::INFO)
            .finish();

        let expected_backup = path.with_extension("db.pre-v0");
        let backup_path_str = expected_backup.to_string_lossy().to_string();

        tracing::subscriber::with_default(subscriber, || {
            migrate_db(&mut conn, path.to_str().unwrap()).unwrap();
        });

        let output = String::from_utf8(buf.lock().unwrap().clone()).unwrap();
        assert!(
            output.contains("Database backup created"),
            "expected INFO log containing 'Database backup created'; got:\n{output}"
        );
        assert!(
            output.contains(&backup_path_str),
            "expected INFO log containing backup path {}; got:\n{output}",
            backup_path_str
        );
    }

    // Helper: ensure details column exists and is nullable.
    #[test]
    fn helper_details_nullable() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "helper.db");
        let mut conn = open_at_version_0(&path);
        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        conn.execute(
            "INSERT INTO schema_migrations (version, name, applied_at) VALUES (999, 'test', 0)",
            [],
        )
        .unwrap();
    }

    // TC-83-005: CHECK-constraint migration succeeds when all rows satisfy
    // the invariant (verified rows have a signature; stale rows legitimately
    // have NULL signatures).
    #[test]
    fn tc_83_005_check_constraint_migration_succeeds() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_005.db");
        let mut conn = open_at_version_0(&path);

        // Run migrations up to and including v4 (adds status column, no CHECK yet).
        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[..4]).unwrap();

        // Seed two system rows (system_id is unique per certificate).
        for sys_name in &["sys-verified", "sys-stale"] {
            conn.execute(
                "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'fallow')",
                rusqlite::params![*sys_name, vec![0u8; 128], vec![0u8; 64], vec![0u8; 32], vec![0u8; 16]],
            )
            .unwrap();
        }
        let verified_system_id: i64 = conn.last_insert_rowid() - 1;
        let stale_system_id: i64 = conn.last_insert_rowid();

        // Verified row with non-NULL signature.
        conn.execute(
            "INSERT INTO genesis_certificates
             (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'provisional', 1, 'verified')",
            rusqlite::params![verified_system_id, vec![1u8; 128], vec![1u8; 16], vec![1u8; 32], vec![2u8; 64]],
        )
        .unwrap();
        let verified_id: i64 = conn.last_insert_rowid();

        // Stale row with NULL signature.
        conn.execute(
            "INSERT INTO genesis_certificates
             (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status)
             VALUES (?1, ?2, ?3, ?4, NULL, 'invalid', 2, 'unverified-stale')",
            rusqlite::params![stale_system_id, vec![3u8; 128], vec![3u8; 16], vec![3u8; 32]],
        )
        .unwrap();
        let stale_id: i64 = conn.last_insert_rowid();

        // Run the CHECK-constraint migration (v4 -> v5).
        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[4..5]).unwrap();

        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 5);

        // Row ids and statuses preserved in the same table.
        let rows: Vec<(i64, String, Option<Vec<u8>>)> = conn
            .prepare("SELECT id, status, node_signature FROM genesis_certificates ORDER BY id")
            .unwrap()
            .query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, Option<Vec<u8>>>(2)?))
            })
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].0, verified_id);
        assert_eq!(rows[0].1, "verified");
        assert!(rows[0].2.is_some());
        assert_eq!(rows[1].0, stale_id);
        assert_eq!(rows[1].1, "unverified-stale");
        assert!(rows[1].2.is_none());

        // The CHECK constraint is present in the schema.
        let ddl: String = conn
            .query_row(
                "SELECT sql FROM sqlite_master WHERE type = 'table' AND name = 'genesis_certificates'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(ddl.contains("chk_genesis_cert_signature"));
    }

    // TC-83-006: CHECK-constraint migration aborts if a row claims verified
    // status while its node_signature is NULL.
    #[test]
    fn tc_83_006_check_constraint_migration_aborts_on_invalid_row() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_006.db");
        let mut conn = open_at_version_0(&path);

        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[..4]).unwrap();

        conn.execute(
            "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'fallow')",
            rusqlite::params!["sys", vec![0u8; 128], vec![0u8; 64], vec![0u8; 32], vec![0u8; 16]],
        )
        .unwrap();
        let system_id: i64 = conn.last_insert_rowid();

        // Mis-flagged row: status='verified' but signature is NULL.
        conn.execute(
            "INSERT INTO genesis_certificates
             (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status)
             VALUES (?1, ?2, ?3, ?4, NULL, 'invalid', 1, 'verified')",
            rusqlite::params![system_id, vec![1u8; 128], vec![1u8; 16], vec![1u8; 32]],
        )
        .unwrap();

        let err = migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[4..5])
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("enforce genesis certificate signature check constraint"),
            "error should identify the failing migration: {}",
            msg
        );

        // Version must remain 4 and the row must still exist unchanged.
        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 4);

        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM genesis_certificates", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 1);
    }

    // TC-83-006b: an unverified-stale row is never deleted or moved to a side
    // table across successive migrations.
    #[test]
    fn tc_83_006b_stale_row_persists_across_migrations() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_83_006b.db");
        let mut conn = open_at_version_0(&path);

        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[..4]).unwrap();

        conn.execute(
            "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'fallow')",
            rusqlite::params!["sys", vec![0u8; 128], vec![0u8; 64], vec![0u8; 32], vec![0u8; 16]],
        )
        .unwrap();
        let system_id: i64 = conn.last_insert_rowid();

        conn.execute(
            "INSERT INTO genesis_certificates
             (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status)
             VALUES (?1, ?2, ?3, ?4, NULL, 'invalid', 1, 'unverified-stale')",
            rusqlite::params![system_id, vec![1u8; 128], vec![1u8; 16], vec![1u8; 32]],
        )
        .unwrap();
        let stale_id: i64 = conn.last_insert_rowid();

        // Run the CHECK migration, then a no-op re-run.
        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[4..5]).unwrap();
        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        let row: (i64, String, Option<Vec<u8>>) = conn
            .query_row(
                "SELECT id, status, node_signature FROM genesis_certificates WHERE id = ?1",
                [stale_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(row.0, stale_id);
        assert_eq!(row.1, "unverified-stale");
        assert!(row.2.is_none());

        // No quarantine / side table exists.
        let side_tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .filter(|n| n.contains("quarantine") || n.contains("stale") || n.contains("unverified"))
            .collect();
        assert!(side_tables.is_empty(), "unexpected side tables: {:?}", side_tables);
    }

    // TC-80-037f: direct INSERT/UPDATE attempting `status='verified'` with a
    // NULL `node_signature` is rejected by the DB-level CHECK constraint.
    #[test]
    fn tc_80_037f_direct_verified_null_rejected() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_80_037f.db");
        let mut conn = open_at_version_0(&path);
        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        conn.execute(
            "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'fallow')",
            rusqlite::params!["sys", vec![0u8; 128], vec![0u8; 64], vec![0u8; 32], vec![0u8; 16]],
        )
        .unwrap();
        let system_id: i64 = conn.last_insert_rowid();

        let err = conn
            .execute(
                "INSERT INTO genesis_certificates
                 (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status)
                 VALUES (?1, ?2, ?3, ?4, NULL, 'invalid', 1, 'verified')",
                rusqlite::params![system_id, vec![1u8; 128], vec![1u8; 16], vec![1u8; 32]],
            )
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("CHECK constraint failed"),
            "expected CHECK constraint failure; got: {}",
            msg
        );

        // Flipping an existing unverified-stale row to verified without a
        // signature is also rejected.
        conn.execute(
            "INSERT INTO genesis_certificates
             (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status)
             VALUES (?1, ?2, ?3, ?4, NULL, 'invalid', 1, 'unverified-stale')",
            rusqlite::params![system_id, vec![1u8; 128], vec![1u8; 16], vec![1u8; 32]],
        )
        .unwrap();
        let err = conn
            .execute(
                "UPDATE genesis_certificates SET status = 'verified' WHERE system_id = ?1",
                [system_id],
            )
            .unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("CHECK constraint failed"),
            "expected CHECK constraint failure on UPDATE; got: {}",
            msg
        );
    }

    // =========================================================================
    // TC-016-009 (SE Run #1692 Chunk 1, issue #16 / AC3): additive v6 -> v7
    // migration creating `discovered_systems`.
    // =========================================================================
    #[test]
    fn tc_16_009_additive_v6_to_v7_discovered_systems_schema() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_16_009.db");
        let mut conn = open_at_version_0(&path);

        // 1. Build a REAL v6 database (all migrations up to and including v5
        //    -> v6), carrying pre-existing systems / planets / moons /
        //    genesis certificate / provider rows that v7 must not disturb.
        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[..6]).unwrap();
        assert_eq!(
            conn.pragma_query_value(None, "user_version", |row| row.get::<_, i32>(0)).unwrap(),
            6,
            "precondition: database must be at v6 before the v7 migration"
        );

        let seed_rows: [(&str, [u8; 128]); 2] = [
            ("tc16-009-sys-a", [0x11u8; 128]),
            ("tc16-009-sys-b", [0x22u8; 128]),
        ];
        let mut preexisting_system_ids: Vec<i64> = Vec::new();
        for (sys_name, genome) in &seed_rows {
            conn.execute(
                "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'fallow')",
                rusqlite::params![sys_name, genome.to_vec(), vec![0u8; 64], vec![0u8; 32], vec![0u8; 16]],
            )
            .unwrap();
            let system_id = conn.last_insert_rowid();
            preexisting_system_ids.push(system_id);
            conn.execute(
                "INSERT INTO planets (system_id, orbital_index, raw_genome, body_type, orbital_radius_au, surface_temp_avg, habitability_score)
                 VALUES (?1, 0, ?2, 0, 1.0, 280.0, 128)",
                rusqlite::params![system_id, vec![0x33u8; 512]],
            )
            .unwrap();
            let planet_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO moons (planet_id, orbital_index, raw_genome, mass_earth, surface_temp_avg)
                 VALUES (?1, 0, ?2, 0.01, 200.0)",
                rusqlite::params![planet_id, vec![0x44u8; 256]],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO genesis_certificates
                 (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, 'weak', 1700000000, 'verified')",
                rusqlite::params![system_id, genome.to_vec(), vec![1u8; 16], vec![1u8; 32], vec![2u8; 64]],
            )
            .unwrap();
            let cert_id = conn.last_insert_rowid();
            conn.execute(
                "INSERT INTO genesis_providers
                 (certificate_id, provider_pubkey, provider_index, genome_hash, verification_signature, verified_at)
                 VALUES (?1, ?2, 0, ?3, ?4, 1700000000)",
                rusqlite::params![cert_id, vec![0xABu8; 32], vec![0x55u8; 32], vec![3u8; 64]],
            )
            .unwrap();
        }
        let pre_systems: i32 = conn
            .query_row("SELECT COUNT(*) FROM systems", [], |row| row.get(0))
            .unwrap();
        let pre_planets: i32 = conn
            .query_row("SELECT COUNT(*) FROM planets", [], |row| row.get(0))
            .unwrap();
        let pre_moons: i32 = conn
            .query_row("SELECT COUNT(*) FROM moons", [], |row| row.get(0))
            .unwrap();
        let pre_certs: i32 = conn
            .query_row("SELECT COUNT(*) FROM genesis_certificates", [], |row| row.get(0))
            .unwrap();
        let pre_providers: i32 = conn
            .query_row("SELECT COUNT(*) FROM genesis_providers", [], |row| row.get(0))
            .unwrap();
        // Derivation: 2 seeded systems x (1 planet + 1 moon + 1 certificate +
        // 1 provider) each → 2 / 2 / 2 / 2 / 2.
        assert_eq!((pre_systems, pre_planets, pre_moons, pre_certs, pre_providers), (2, 2, 2, 2, 2));

        // Precondition: no `discovered_systems` table exists at v6.
        let has_table: bool = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'discovered_systems'",
                [],
                |row| row.get::<_, i32>(0),
            )
            .unwrap()
            > 0;
        assert!(!has_table, "precondition: discovered_systems must not exist at v6");

        // 2. Migrate to v7, then run the SAME scoped slice a SECOND time —
        //    the second run must be a zero-write no-op (idempotency).
        //    RE-BASELINED (SE Run #1715, TC-030-001): scoped to
        //    `&MIGRATIONS[..7]` so this test stays a PURE v6 -> v7 test
        //    (CURRENT_SCHEMA_VERSION is now 8; the v7 -> v8 leg and its
        //    full sqlite_master parity are covered by tc_030_001/002,
        //    and the fresh-vs-migrated comparison below upgrades to v8
        //    first so it still compares like with like).
        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[..7]).unwrap();
        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[..7]).unwrap();

        // 3. Version + audit assertions.
        let version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        // RE-BASELINED (SE Run #1715): the CURRENT_SCHEMA_VERSION pin is
        // dropped (it is now 8 while this DB deliberately stops at v7).
        assert_eq!(version, 7);
        // 6 prior audit rows + exactly one new v7 row = 7 (derivation:
        // migrations v1..v6 each insert one row; v6 -> v7 inserts row 7).
        let audit_count: i32 = conn
            .query_row("SELECT COUNT(*) FROM schema_migrations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(audit_count, 7, "second run must not add audit rows");
        let v7_row: (i32, String) = conn
            .query_row(
                "SELECT version, name FROM schema_migrations WHERE version = 7",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(v7_row, (7, "add discovered systems catalog".to_string()));

        // Pre-migration backup exists (online backup taken before the v6 ->
        // v7 transaction opened; from_version = 6 → `*.pre-v6`).
        let backup_path = path.with_extension("db.pre-v6");
        assert!(backup_path.exists(), "pre-v6 backup should exist at {}", backup_path.display());
        // The backup must still be at v6 (taken BEFORE the migration).
        {
            let backup_conn = Connection::open(&backup_path).unwrap();
            let backup_version: i32 = backup_conn
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap();
            assert_eq!(backup_version, 6, "backup is a pre-migration v6 snapshot");
            let backup_has_table: bool = backup_conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'discovered_systems'",
                    [],
                    |row| row.get::<_, i32>(0),
                )
                .unwrap()
                > 0;
            assert!(!backup_has_table, "backup must not contain discovered_systems");
        }

        // All pre-existing v6 rows are intact — v7 is purely additive.
        let post_systems: i32 = conn
            .query_row("SELECT COUNT(*) FROM systems", [], |row| row.get(0))
            .unwrap();
        let post_planets: i32 = conn
            .query_row("SELECT COUNT(*) FROM planets", [], |row| row.get(0))
            .unwrap();
        let post_moons: i32 = conn
            .query_row("SELECT COUNT(*) FROM moons", [], |row| row.get(0))
            .unwrap();
        let post_certs: i32 = conn
            .query_row("SELECT COUNT(*) FROM genesis_certificates", [], |row| row.get(0))
            .unwrap();
        let post_providers: i32 = conn
            .query_row("SELECT COUNT(*) FROM genesis_providers", [], |row| row.get(0))
            .unwrap();
        assert_eq!((post_systems, post_planets, post_moons, post_certs, post_providers), (2, 2, 2, 2, 2));
        for (i, &system_id) in preexisting_system_ids.iter().enumerate() {
            let name: String = conn
                .query_row("SELECT name FROM systems WHERE id = ?1", [system_id], |row| row.get(0))
                .unwrap();
            assert_eq!(name, seed_rows[i].0, "seeded row {i} must be untouched");
        }

        // 4. CHECK constraint: direct SQL INSERTs with uncommitted statuses
        //    ('candidate', 'discarded') are rejected by the storage layer.
        for bad_status in ["candidate", "discarded"] {
            let result = conn.execute(
                "INSERT INTO discovered_systems
                 (system_id, name, status, host_peer_id, host_node_pubkey, genesis_pubkey, star_genome,
                  spectral_class, orbital_slots, metallicity, x, y, z, arm_index, galactic_radius,
                  cert_strength, certificate_json, provider_pubkeys_json,
                  announce_timestamp, announce_signature, first_discovered_at)
                 VALUES ('deadbeefdeadbeefdeadbeefdeadbeef', 'bad', ?1, 'peer', x'00', x'00', x'00',
                         'G', 5, 0.0, 0.0, 0.0, 0.0, 0, 0.0,
                         'weak', '{}', '[]', 0, x'00', 0)",
                [bad_status],
            );
            assert!(result.is_err(), "status {bad_status:?} must be rejected");
            let msg = result.unwrap_err().to_string();
            assert!(
                msg.contains("CHECK constraint failed"),
                "expected CHECK constraint failure for {bad_status:?}; got: {msg}"
            );
        }
        // Zero rows leaked in by the rejected INSERTs.
        let ds_count: i32 = conn
            .query_row("SELECT COUNT(*) FROM discovered_systems", [], |row| row.get(0))
            .unwrap();
        assert_eq!(ds_count, 0);

        // 5. Indexes and columns exist exactly as specified (§2.3).
        for idx in [
            "idx_discovered_systems_host_peer",
            "idx_discovered_systems_pubkey",
            "idx_discovered_systems_name",
        ] {
            let exists: bool = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                    [idx],
                    |row| row.get::<_, i32>(0),
                )
                .unwrap()
                > 0;
            assert!(exists, "index {idx} must exist after v7 migration");
        }
        let expected_columns = [
            "system_id", "name", "status", "host_peer_id", "host_node_pubkey", "genesis_pubkey",
            "star_genome", "spectral_class", "orbital_slots", "metallicity", "x", "y", "z",
            "arm_index", "galactic_radius", "homeworld_name", "homeworld_orbital_index",
            "species_name", "cert_strength", "certificate_json", "provider_pubkeys_json",
            "announce_timestamp", "announce_signature", "first_discovered_at", "last_seen_online_at",
        ];
        let actual_columns: Vec<String> = conn
            .prepare("SELECT name FROM pragma_table_info('discovered_systems') ORDER BY cid")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .filter_map(|r| r.ok())
            .collect();
        assert_eq!(actual_columns, expected_columns.to_vec(), "column set/order must match §2.3 DDL");

        // 6. Fresh `create_fresh_schema` database yields the IDENTICAL schema
        //    (same table + index DDL text) as the migrated database.
        //    RE-BASELINED (SE Run #1715, TC-030-001): the fresh DB now
        //    initializes directly at v8 (with the additive v8 columns),
        //    so bring the migrated DB from v7 up to v8 with migrate_db
        //    BEFORE comparing — comparing a v7-migrated DB against a
        //    v8-fresh DB would compare unlike shapes.
        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();
        let fresh_tmp = TempDir::new().unwrap();
        let fresh_path = temp_db_path(&fresh_tmp, "tc_16_009_fresh.db");
        let mut fresh_conn = Connection::open(&fresh_path).unwrap();
        create_fresh_schema(&mut fresh_conn).unwrap();
        let fresh_version: i32 = fresh_conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(fresh_version, CURRENT_SCHEMA_VERSION, "fresh DB initializes at the current version");
        let migrated_version: i32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(migrated_version, CURRENT_SCHEMA_VERSION, "migrated DB must reach the current version before the schema comparison");

        let schema_objects = |c: &Connection| -> Vec<(String, String)> {
            let mut stmt = c
                .prepare(
                    "SELECT name, sql FROM sqlite_master
                     WHERE (type = 'table' OR type = 'index')
                       AND name LIKE 'idx_discovered_systems%'
                       OR (type = 'table' AND name = 'discovered_systems')
                     ORDER BY name",
                )
                .unwrap();
            stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)))
                .unwrap()
                .filter_map(|r| r.ok())
                .collect()
        };
        assert_eq!(
            schema_objects(&conn),
            schema_objects(&fresh_conn),
            "migrated v8 schema must equal fresh-schema v8 schema"
        );
    }

    /// Seed one minimal `discovered_systems` row on a v7-shaped schema
    /// (TC-030-001/002 fixtures).  Raw SQL keeps the fixture independent of
    /// the daemon-side upsert (these tests target the migration layer).
    fn seed_v7_discovered_row(
        conn: &Connection,
        system_id: &str,
        announce_ts: i64,
        first_seen: i64,
        last_seen_online_ms: Option<i64>,
    ) {
        conn.execute(
            "INSERT INTO discovered_systems
             (system_id, name, status, host_peer_id, host_node_pubkey, genesis_pubkey, star_genome,
              spectral_class, orbital_slots, metallicity, x, y, z, arm_index, galactic_radius,
              cert_strength, certificate_json, provider_pubkeys_json,
              announce_timestamp, announce_signature, first_discovered_at, last_seen_online_at)
             VALUES (?1, ?2, 'fallow', 'seed-peer', x'00', x'00', x'00',
                     'G', 5, 0.0, 0.0, 0.0, 0.0, 0, 0.0,
                     'weak', '{}', '[]', ?3, x'00', ?4, ?5)",
            rusqlite::params![
                system_id,
                format!("Seed-{system_id}"),
                announce_ts,
                first_seen,
                last_seen_online_ms
            ],
        )
        .unwrap();
    }

    // =========================================================================
    // TC-030-001 (SE Run #1715, issue #30): fresh v8 vs. migrated v7 -> v8
    // bit-for-bit sqlite_master.sql parity, `.pre-v7` backup, and
    // migrate_db idempotency.
    // =========================================================================
    #[test]
    fn tc_030_001_fresh_v8_vs_migrated_v7_schema_parity() {
        let tmp = TempDir::new().unwrap();
        let fresh_path = temp_db_path(&tmp, "tc_030_001_fresh.db");
        let upgraded_path = temp_db_path(&tmp, "tc_030_001_upgraded.db");

        // 1. Fresh DB: `init_or_migrate_db` detects an empty database and
        //    creates the v8 schema directly (create_fresh_schema +
        //    apply_discovered_systems_v8_columns).
        {
            let mut conn = Connection::open(&fresh_path).unwrap();
            init_or_migrate_db(&mut conn, fresh_path.to_str().unwrap()).unwrap();
            let version: i32 = conn
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap();
            assert_eq!(version, CURRENT_SCHEMA_VERSION);
        }

        // 2. Upgraded DB: build a REAL v7 database, seed 2 rows, then run
        //    migrate_db (v7 -> v8 only — every earlier step is skipped
        //    because its to_version is already reached).
        // WHY a bare Connection (not `open_at_version_0`): that helper
        // mints a `preexisting` marker table to defeat the fresh-DB check,
        // but `migrate_with_migrations` never consults freshness — and a
        // fixture-only table would break the sqlite_master parity below.
        {
            let mut conn = Connection::open(&upgraded_path).unwrap();
            migrate_with_migrations(
                &mut conn,
                upgraded_path.to_str().unwrap(),
                &MIGRATIONS[..7],
            )
            .unwrap();
            let v7: i32 = conn
                .pragma_query_value(None, "user_version", |row| row.get(0))
                .unwrap();
            assert_eq!(v7, 7, "precondition: upgraded DB starts at v7");
            seed_v7_discovered_row(&conn, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 1_700_000_100, 1_700_000_500, Some(1_700_000_600_000));
            seed_v7_discovered_row(&conn, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", 1_700_000_200, 1_700_000_550, None);
            migrate_db(&mut conn, upgraded_path.to_str().unwrap()).unwrap();
        }

        // Outcome 1: the `{db}.pre-v7` online backup exists, opens cleanly,
        // and is a pre-migration v7 snapshot.
        let backup_path = upgraded_path.with_extension("db.pre-v7");
        assert!(backup_path.exists(), "pre-v7 backup should exist");
        {
            let backup_conn = Connection::open(&backup_path).unwrap();
            let max_version: i32 = backup_conn
                .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| row.get(0))
                .unwrap();
            assert_eq!(max_version, 7, "backup is a pre-migration v7 snapshot");
            // The backup still has the v7 column shape (no origin columns).
            let has_v8: bool = backup_conn
                .query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('discovered_systems') WHERE name = 'origin_created_at'",
                    [],
                    |row| row.get::<_, i32>(0),
                )
                .unwrap()
                > 0;
            assert!(!has_v8, "backup must predate the v8 columns");
        }

        // Outcome 2: the upgraded DB reports MAX(version) == 8 with exactly
        // 8 audit rows.
        {
            let conn = Connection::open(&upgraded_path).unwrap();
            let (max_version, count): (i32, i32) = conn
                .query_row(
                    "SELECT MAX(version), COUNT(*) FROM schema_migrations",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(max_version, 8);
            assert_eq!(count, 8, "v1..v8 migrations must each carry one audit row");
        }

        // Outcome 3: bit-for-bit identical sqlite_master.sql between the
        // fresh v8 DB and the migrated v7 -> v8 DB (TC-030-001's core
        // parity invariant — catches any fresh-vs-migration DDL drift,
        // including the schema_migrations ALTER-rewrite subtlety).
        let schema_objects = |path: &PathBuf| -> Vec<(String, String, Option<String>)> {
            let conn = Connection::open(path).unwrap();
            // WHY the explicit statement binding: a chained temporary
            // Statement in the tail expression would outlive `conn` in
            // the closure's drop order (E0597).
            let mut stmt = conn
                .prepare(
                    "SELECT type, name, sql FROM sqlite_master
                     WHERE name NOT LIKE 'sqlite_%' ORDER BY type, name",
                )
                .unwrap();
            stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get(2)?))
            })
            .unwrap()
            .filter_map(|r| r.ok())
            .collect()
        };
        let fresh_objects = schema_objects(&fresh_path);
        let upgraded_objects = schema_objects(&upgraded_path);
        assert!(!fresh_objects.is_empty(), "fixture sanity: objects exist");
        assert_eq!(
            fresh_objects, upgraded_objects,
            "fresh v8 and migrated v7 -> v8 sqlite_master.sql must be bit-for-bit identical"
        );

        // Outcome 4: running migrate_db a second time on the upgraded DB is
        // a no-op — the version stays 8, no audit rows duplicate, and no
        // additional backup appears.
        {
            let mut conn = Connection::open(&upgraded_path).unwrap();
            migrate_db(&mut conn, upgraded_path.to_str().unwrap()).unwrap();
            let (version, count): (i32, i32) = conn
                .query_row(
                    "SELECT MAX(version), COUNT(*) FROM schema_migrations",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .unwrap();
            assert_eq!(version, 8, "idempotent re-run must stay at v8");
            assert_eq!(count, 8, "idempotent re-run must not duplicate audit rows");
            assert!(
                !upgraded_path.with_extension("db.pre-v8").exists(),
                "a no-op re-run must not mint a new backup"
            );
        }
    }

    // =========================================================================
    // TC-030-002 (SE Run #1715, issue #30): v7 -> v8 data backfill semantics
    // and the CHECK(origin_is_live_ceremony IN (0, 1)) boundary values.
    // =========================================================================
    #[test]
    fn tc_030_002_v7_to_v8_backfill_and_constraint_bva() {
        let tmp = TempDir::new().unwrap();
        let path = temp_db_path(&tmp, "tc_030_002.db");
        let mut conn = open_at_version_0(&path);

        // Precondition: a REAL v7 database.
        migrate_with_migrations(&mut conn, path.to_str().unwrap(), &MIGRATIONS[..7]).unwrap();

        // Row A: previously online (last_seen_online_at set).
        // Row B: never seen online.  Row C: boundary zero announce timestamp.
        seed_v7_discovered_row(&conn, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 1_700_000_100, 1_700_000_500, Some(1_700_000_600_000));
        seed_v7_discovered_row(&conn, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb", 1_700_000_200, 1_700_000_550, None);
        seed_v7_discovered_row(&conn, "cccccccccccccccccccccccccccccccc", 0, 1_700_000_600, None);

        // Input 1: run the v7 -> v8 migration.
        migrate_db(&mut conn, path.to_str().unwrap()).unwrap();

        let backfilled = |id: &str| -> (i64, i64, Option<i64>) {
            conn.query_row(
                "SELECT origin_created_at, origin_is_live_ceremony, last_probed_at
                 FROM discovered_systems WHERE system_id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
        };

        // Outcome 1 (Row A): origin_created_at backfilled from
        // announce_timestamp (NOT first_discovered_at), ceremony flag 0,
        // and last_probed_at backfilled from last_seen_online_at so the
        // row lands in the probed-online state — never unprobed `null`.
        assert_eq!(
            backfilled("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            (1_700_000_100, 0, Some(1_700_000_600_000))
        );
        // Outcome 2 (Row B): unprobed v7 remote row stays `online: null`
        // (both liveness columns NULL) — the #33 epistemic fix.
        assert_eq!(
            backfilled("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
            (1_700_000_200, 0, None)
        );
        // Outcome 3 (Row C): boundary zero timestamp is preserved as 0
        // (the backfill's WHERE origin_created_at = 0 matches, but the
        // value it copies is announce_timestamp = 0 itself).
        assert_eq!(
            backfilled("cccccccccccccccccccccccccccccccc"),
            (0, 0, None)
        );

        // Outcome 4 — BVA on CHECK (origin_is_live_ceremony IN (0, 1)):
        // 0 and 1 succeed; -1 and 2 fail with a CHECK constraint error,
        // on both the INSERT and the UPDATE paths.
        for bad in [-1i64, 2] {
            let err = conn
                .execute(
                    "UPDATE discovered_systems SET origin_is_live_ceremony = ?1
                     WHERE system_id = 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'",
                    [bad],
                )
                .unwrap_err();
            assert!(
                err.to_string().contains("CHECK constraint failed"),
                "UPDATE with {bad} must fail the CHECK constraint; got: {err}"
            );
            let err = conn
                .execute(
                    "INSERT INTO discovered_systems
                     (system_id, name, status, host_peer_id, host_node_pubkey, genesis_pubkey, star_genome,
                      spectral_class, orbital_slots, metallicity, x, y, z, arm_index, galactic_radius,
                      cert_strength, certificate_json, provider_pubkeys_json,
                      announce_timestamp, announce_signature, first_discovered_at,
                      origin_created_at, origin_is_live_ceremony)
                     VALUES ('dddddddddddddddddddddddddddddddd', 'bad', 'fallow', 'p', x'00', x'00', x'00',
                             'G', 5, 0.0, 0.0, 0.0, 0.0, 0, 0.0,
                             'weak', '{}', '[]', 1, x'00', 1, 1, ?1)",
                    [bad],
                )
                .unwrap_err();
            assert!(
                err.to_string().contains("CHECK constraint failed"),
                "INSERT with {bad} must fail the CHECK constraint; got: {err}"
            );
        }
        for good in [0i64, 1] {
            conn.execute(
                "UPDATE discovered_systems SET origin_is_live_ceremony = ?1
                 WHERE system_id = 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'",
                [good],
            )
            .unwrap_or_else(|e| panic!("UPDATE with {good} must pass the CHECK constraint: {e}"));
        }
        // Restore the exercised row to 0 so the fixture stays consistent.
        conn.execute(
            "UPDATE discovered_systems SET origin_is_live_ceremony = 0
             WHERE system_id = 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'",
            [],
        )
        .unwrap();
        // Zero rows leaked by the rejected INSERTs.
        let count: i32 = conn
            .query_row("SELECT COUNT(*) FROM discovered_systems", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 3);
    }
}
