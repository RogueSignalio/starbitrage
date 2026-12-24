use anyhow::{Context, Result as AnyhowResult};
use rusqlite::{Connection, Result as SqlResult, params};
use crate::genesis::{System, Planet, Moon, BodyType, GalacticPosition};
use crate::genesis::star::parse_star;
use crate::genesis::planet::{parse_planet};
use crate::genesis::moon::{SubOrbitalBodyType, parse_moon};
use crate::physics::ElementPresence;
use std::path::{Path, PathBuf};

/// Fallback DB path used only when $HOME is unset (CI / unusual environments).
pub mod migrate;
pub mod attestation;
pub mod rotation_store;

/// Fallback DB filename (#112 A3 rename: starbitrage.db).
pub const DEFAULT_DB_PATH: &str = "starbitrage.db";

/// Resolve the path to the SQLite database file.
///
/// Precedence (highest first) (#112 A3, STARBITRAGE-only since #120 3A):
/// 1. `cli_override` — explicit `--db <path>` flag on the command line
/// 2. `$STARBITRAGE_DATA_DIR/starbitrage.db` — primary env var
/// 3. `$HOME/.starbitrage/starbitrage.db` — user default; auto-creates dir (mode 0700)
/// 4. `./starbitrage.db` — fallback when $HOME is unset (warns to stderr)
///
/// Legacy pre-rename data-dir spellings are NOT consulted anywhere (#120
/// 3A / TC-120-012).  For cases 2-3 the data directory is created
/// automatically with mode 0700 if
/// it does not yet exist.  Errors (e.g. path exists but is a file, permission
/// denied) are returned as `Err(String)` so the caller can print them and
/// exit.
pub fn resolve_data_path(cli_override: Option<&str>) -> Result<PathBuf, String> {
    let starbitrage_data_dir = std::env::var("STARBITRAGE_DATA_DIR")
        .ok()
        .filter(|s| !s.is_empty());
    let home = std::env::var("HOME")
        .ok()
        .filter(|s| !s.is_empty());
    let (path, warnings) = resolve_data_path_inner(
        cli_override,
        starbitrage_data_dir.as_deref(),
        home.as_deref(),
    )?;
    // WHY both sinks: tracing covers the daemon (which installs a
    // subscriber); eprintln covers CLI subprocesses (e.g. `sb init`) that
    // never install one.  The warning names the legacy -> primary pair and
    // never includes any secret material (TC-112-030).
    for warning in &warnings {
        tracing::warn!("{}", warning);
        eprintln!("warning: {}", warning);
    }
    Ok(path)
}

/// Inner, testable implementation of path resolution (#112 A3, TC-112-030).
///
/// Accepts env-var values as parameters so unit tests can drive them without
/// touching the real process environment.  Returns the resolved path plus
/// any deprecation warnings (so tests can assert on them without capturing
/// stderr).
fn resolve_data_path_inner(
    cli_override: Option<&str>,
    starbitrage_data_dir: Option<&str>,
    home: Option<&str>,
) -> Result<(PathBuf, Vec<String>), String> {
    let mut warnings: Vec<String> = Vec::new();

    // Priority 1: explicit CLI --db flag
    if let Some(path) = cli_override {
        return Ok((PathBuf::from(path), warnings));
    }

    // Priority 2: $STARBITRAGE_DATA_DIR (primary, #112 A3)
    if let Some(dir_str) = starbitrage_data_dir {
        let dir_path = PathBuf::from(dir_str);

        // Reject if the path exists but is a regular file (not a directory)
        if dir_path.exists() && !dir_path.is_dir() {
            return Err(format!(
                "STARBITRAGE_DATA_DIR path exists but is not a directory: {}",
                dir_path.display()
            ));
        }

        // Auto-create the directory if absent
        if !dir_path.exists() {
            ensure_data_dir(&dir_path)?;
        }

        return Ok((dir_path.join(DEFAULT_DB_PATH), warnings));
    }

    // Priority 3: $HOME/.starbitrage/starbitrage.db
    if let Some(home_str) = home {
        let starbitrage_dir = PathBuf::from(home_str).join(".starbitrage");
        if !starbitrage_dir.exists() {
            ensure_data_dir(&starbitrage_dir)?;
        }
        return Ok((starbitrage_dir.join(DEFAULT_DB_PATH), warnings));
    }

    // Priority 4: fallback (CI / no $HOME)
    warnings.push("$HOME is not set; using ./starbitrage.db as fallback".to_string());
    Ok((PathBuf::from(DEFAULT_DB_PATH), warnings))
}

/// Create `path` (and any missing parents) with mode 0700.
///
/// Returns `Err(String)` with a human-readable message if creation fails.
fn ensure_data_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| {
        format!(
            "Failed to create data directory '{}': {}",
            path.display(),
            e
        )
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o700);
        std::fs::set_permissions(path, perms).map_err(|e| {
            format!(
                "Failed to set permissions on '{}': {}",
                path.display(),
                e
            )
        })?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{delete_system, init_db, load_verification_data, resolve_data_path, resolve_data_path_inner, store_system};
    use crate::genesis::generate_system_from_inputs;
    use rusqlite::params;
    use std::path::PathBuf;
    use tempfile::TempDir;

    // --- TC-ENV-001 (re-baselined #112 A3): no data-dir env → defaults to
    // ~/.starbitrage/starbitrage.db ---
    #[test]
    fn tc_env_001_no_env_uses_home_default() {
        let home_dir = TempDir::new().unwrap();
        let (path, warnings) = resolve_data_path_inner(
            None,
            None, // STARBITRAGE_DATA_DIR not set
            Some(home_dir.path().to_str().unwrap()),
        )
        .expect("should succeed");
        // Derivation (#112 A3): the user default is ~/.starbitrage/starbitrage.db.
        assert_eq!(
            path,
            home_dir.path().join(".starbitrage").join("starbitrage.db")
        );
        assert!(home_dir.path().join(".starbitrage").exists(), "dir must be created");
        assert!(warnings.is_empty(), "no deprecation warnings on the primary default");
    }

    // --- TC-ENV-002 (re-baselined #112 A3): STARBITRAGE_DATA_DIR set to an
    // existing dir → uses that path ---
    #[test]
    fn tc_env_002_data_dir_env_existing() {
        let data_dir = TempDir::new().unwrap();
        let (path, warnings) = resolve_data_path_inner(
            None,
            Some(data_dir.path().to_str().unwrap()),
            None,
        )
        .expect("should succeed");
        assert_eq!(path, data_dir.path().join("starbitrage.db"));
        assert!(warnings.is_empty(), "primary env var never warns");
    }

    // --- TC-ENV-003: relative path resolved correctly ---
    #[test]
    fn tc_env_003_relative_path() {
        let work_dir = TempDir::new().unwrap();
        let relative = format!("{}/mydata", work_dir.path().display());
        let (path, _warnings) =
            resolve_data_path_inner(None, Some(&relative), None).expect("should succeed");
        assert!(path.ends_with("starbitrage.db"));
        assert!(path.parent().unwrap().exists(), "dir must be auto-created");
    }

    // --- TC-ENV-004: STARBITRAGE_DATA_DIR points to nonexistent dir → auto-creates ---
    #[test]
    fn tc_env_004_nonexistent_dir_is_created() {
        let base = TempDir::new().unwrap();
        let new_dir = base.path().join("new_data_dir");
        assert!(!new_dir.exists());
        let (path, _warnings) = resolve_data_path_inner(None, Some(new_dir.to_str().unwrap()), None)
        .expect("should succeed");
        assert_eq!(path, new_dir.join("starbitrage.db"));
        assert!(new_dir.exists(), "dir must have been created");
    }

    // --- TC-ENV-005: CLI override takes highest precedence ---
    #[test]
    fn tc_env_005_cli_override_highest_priority() {
        let tmp = TempDir::new().unwrap();
        let cli_path = tmp.path().join("explicit.db").to_str().unwrap().to_owned();
        let (path, _warnings) = resolve_data_path_inner(
            Some(&cli_path),
            Some("/some/env/dir"),
            Some("/some/home"),
        )
        .expect("should succeed");
        assert_eq!(path, PathBuf::from(&cli_path));
    }

    // --- TC-ENV-006: empty env values treated as unset by the public wrapper
    // → falls back to HOME ---
    #[test]
    fn tc_env_006_empty_env_falls_back_to_home() {
        // The public resolve_data_path() filters out empty strings before calling inner.
        // Here we test inner directly: None means env var was absent/empty.
        let home_dir = TempDir::new().unwrap();
        let (path, warnings) = resolve_data_path_inner(
            None,
            None, // empty → treated as unset by caller
            Some(home_dir.path().to_str().unwrap()),
        )
        .expect("should succeed");
        assert_eq!(
            path,
            home_dir.path().join(".starbitrage").join("starbitrage.db")
        );
        assert!(warnings.is_empty());
    }

    // --- TC-ENV-007: STARBITRAGE_DATA_DIR set to a file (not a dir) → error ---
    #[test]
    fn tc_env_007_data_dir_is_file_returns_error() {
        let tmp = TempDir::new().unwrap();
        let file_path = tmp.path().join("existingfile");
        std::fs::write(&file_path, b"not a directory").unwrap();
        let result = resolve_data_path_inner(None, Some(file_path.to_str().unwrap()), None);
        assert!(result.is_err(), "should fail when path is a file");
        let msg = result.unwrap_err();
        assert!(
            msg.contains("not a directory"),
            "error should mention 'not a directory': {}",
            msg
        );
    }

    // --- TC-ENV-008: STARBITRAGE_DATA_DIR points into non-writable parent → error ---
    #[test]
    fn tc_env_008_non_writable_parent_returns_error() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = TempDir::new().unwrap();
        let readonly = tmp.path().join("readonly_parent");
        std::fs::create_dir(&readonly).unwrap();
        std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o555)).unwrap();

        let target = readonly.join("mydata");
        let result = resolve_data_path_inner(None, Some(target.to_str().unwrap()), None);
        // Restore permissions so TempDir cleanup works
        std::fs::set_permissions(&readonly, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(result.is_err(), "should fail with non-writable parent");
        let msg = result.unwrap_err();
        assert!(
            msg.contains("Failed to create data directory"),
            "error should mention directory creation failure: {}",
            msg
        );
    }

    // =====================================================================
    // #112 A3 (TC-112-030, re-baselined #120 3A): STARBITRAGE_DATA_DIR-only
    // precedence matrix — legacy data-dir spellings are never a rung.
    // =====================================================================

    // TC-112-030(2): the primary variable wins with ZERO warnings.
    #[test]
    fn tc_112_030_both_set_primary_wins_no_warning() {
        let sb_dir = TempDir::new().unwrap();
        let other_dir = TempDir::new().unwrap();
        let (path, warnings) = resolve_data_path_inner(
            None,
            Some(sb_dir.path().to_str().unwrap()),
            Some(other_dir.path().to_str().unwrap()),
        )
        .expect("should succeed");
        // Derivation (TC-112-030 case 2): /tmp/sb-data/starbitrage.db wins
        // over the $HOME rung.
        assert_eq!(path, sb_dir.path().join("starbitrage.db"));
        assert!(
            warnings.is_empty(),
            "primary variable resolution never warns"
        );
    }

    // TC-120-012 (#120 3A, [ADV][SEAM]): a pre-rename data-dir environment
    // spelling is COMPLETELY ignored — resolution falls through to
    // $HOME/.starbitrage/starbitrage.db (or fails on a CLI-less `sb init`),
    // the legacy directory is never created, and zero warnings are emitted.
    //
    // WHY concat!(): the legacy variable NAME is assembled at runtime so
    // this test's own source text carries no legacy branding literal (the
    // repo-wide zero-tolerance branding audit would otherwise trip on its
    // own fixture).
    #[test]
    fn tc_120_012_legacy_data_dir_completely_ignored() {
        let home_dir = TempDir::new().unwrap();
        let legacy_dir = TempDir::new().unwrap();
        let legacy_target = legacy_dir.path().join("never-created");
        assert!(
            !legacy_target.exists(),
            "pre-condition: the legacy dir must not exist"
        );
        let legacy_var = concat!("TRADE", "WARS_DATA_DIR");

        // Scoped env manipulation: HOME -> home_dir, primary unset, ONLY
        // the legacy spelling set (pointing at a path that does NOT exist).
        struct EnvRestore(String, Option<String>);
        impl Drop for EnvRestore {
            fn drop(&mut self) {
                match &self.1 {
                    Some(v) => std::env::set_var(&self.0, v),
                    None => std::env::remove_var(&self.0),
                }
            }
        }
        let mut restores = Vec::new();
        for var in ["HOME", "STARBITRAGE_DATA_DIR"] {
            let prev = std::env::var(var).ok();
            std::env::remove_var(var);
            restores.push(EnvRestore(var.to_string(), prev));
        }
        let restore_home = {
            let prev = std::env::var("HOME").ok();
            std::env::set_var("HOME", home_dir.path());
            EnvRestore("HOME".to_string(), prev)
        };
        let restore_legacy = {
            let prev = std::env::var(legacy_var).ok();
            std::env::set_var(legacy_var, legacy_target.to_str().unwrap());
            EnvRestore(legacy_var.to_string(), prev)
        };

        // (a) resolve_data_path ignores the legacy spelling: the user
        // default $HOME/.starbitrage/starbitrage.db resolves.
        let path = resolve_data_path(None).expect("should succeed");
        assert_eq!(
            path,
            home_dir.path().join(".starbitrage").join("starbitrage.db"),
            "resolution must fall through to the $HOME default"
        );
        assert!(
            !legacy_target.exists(),
            "the legacy directory must NOT be created"
        );

        // (b) Source inspection: the legacy rung is gone from resolution.
        let src = include_str!("mod.rs");
        assert!(
            !src.contains(concat!("TRADE", "WARS_DATA_DIR")),
            "the legacy data-dir rung must be gone from src/storage/mod.rs"
        );

        drop(restore_legacy);
        drop(restore_home);
        drop(restores);
    }

    // TC-112-030(4): both unset + HOME set → ~/.starbitrage/starbitrage.db.
    #[test]
    fn tc_112_030_home_default() {
        let home = TempDir::new().unwrap();
        let (path, warnings) = resolve_data_path_inner(
            None,
            None,
            Some(home.path().to_str().unwrap()),
        )
        .expect("should succeed");
        // Derivation (TC-112-030 case 4): /tmp/h/.starbitrage/starbitrage.db.
        assert_eq!(
            path,
            home.path().join(".starbitrage").join("starbitrage.db")
        );
        assert!(warnings.is_empty());
        // The created directory carries mode 0700 (TC-112-030).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(home.path().join(".starbitrage"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o700, "auto-created data dir must be 0700");
        }
    }

    // TC-112-030(5): all unset (HOME=None) → ./starbitrage.db + the
    // "$HOME is not set" warning.
    #[test]
    fn tc_112_030_no_home_fallback_warns() {
        let (path, warnings) = resolve_data_path_inner(None, None, None).expect("should succeed");
        // Derivation (TC-112-030 case 5): ./starbitrage.db fallback.
        assert_eq!(path, PathBuf::from("starbitrage.db"));
        assert!(
            warnings
                .iter()
                .any(|w| w.contains("$HOME is not set")),
            "the $HOME-is-unset warning must be reported: {:?}",
            warnings
        );
    }

    // TC-112-030(6): an env-var path that exists as a regular file → Err
    // stating the path exists and is not a directory.
    #[test]
    fn tc_112_030_env_path_is_file_errors() {
        let tmp = TempDir::new().unwrap();
        let file_path = tmp.path().join("sb-regular-file");
        std::fs::write(&file_path, b"file").unwrap();
        let result = resolve_data_path_inner(None, Some(file_path.to_str().unwrap()), None);
        // Derivation (TC-112-030 case 6): descriptive Err, no panic.
        assert!(result.is_err());
        let msg = result.unwrap_err();
        assert!(
            msg.contains("not a directory"),
            "error must state the path exists and is not a directory: {msg}"
        );
    }

    // TC-STOR-102: schema enforces NOT NULL on entropy_pool, node_pubkey, nonce.
    #[test]
    fn tc_stor_102_not_null_enforced_at_schema_level() {
        let conn = init_db(":memory:").unwrap();
        let star_genome = vec![1u8; 4];
        let pool = vec![1u8; 4];
        let pubkey = vec![1u8; 32];
        let nonce = vec![1u8; 16];

        // entropy_pool NULL
        let result = conn.execute(
            "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce) VALUES (?1, ?2, NULL, ?3, ?4)",
            params!["test-null-pool", star_genome.clone(), pubkey.clone(), nonce.clone()],
        );
        assert!(result.is_err(), "schema should reject NULL entropy_pool");

        // node_pubkey NULL
        let result = conn.execute(
            "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce) VALUES (?1, ?2, ?3, NULL, ?4)",
            params!["test-null-pubkey", star_genome.clone(), pool.clone(), nonce.clone()],
        );
        assert!(result.is_err(), "schema should reject NULL node_pubkey");

        // nonce NULL
        let result = conn.execute(
            "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce) VALUES (?1, ?2, ?3, ?4, NULL)",
            params!["test-null-nonce", star_genome.clone(), pool.clone(), pubkey.clone()],
        );
        assert!(result.is_err(), "schema should reject NULL nonce");
    }

    // TC-STOR-103: round-trip integrity for entropy_pool, node_pubkey, nonce.
    #[test]
    fn tc_stor_103_roundtrip_integrity() {
        let conn = init_db(":memory:").unwrap();
        let entropy = vec![0xABu8; 64];
        let pubkey = vec![0xCDu8; 32];
        let nonce = vec![0xEFu8; 16];
        let system = generate_system_from_inputs("test-sys", &entropy, &pubkey, &nonce);
        store_system(&conn, &system).unwrap();
        let (_, loaded_entropy, loaded_pubkey, loaded_nonce, _) =
            load_verification_data(&conn, "test-sys").unwrap().unwrap();
        assert_eq!(loaded_entropy, entropy);
        assert_eq!(loaded_pubkey, pubkey);
        assert_eq!(loaded_nonce, nonce);
    }

    // TC-STOR-109: delete_system removes the full row including all three fields.
    #[test]
    fn tc_stor_109_delete_removes_full_row() {
        let conn = init_db(":memory:").unwrap();
        let entropy = vec![0xABu8; 64];
        let pubkey = vec![0xCDu8; 32];
        let nonce = vec![0xEFu8; 16];
        let system = generate_system_from_inputs("del-test", &entropy, &pubkey, &nonce);
        store_system(&conn, &system).unwrap();
        let deleted = delete_system(&conn, "del-test").unwrap();
        assert!(deleted);
        let result = load_verification_data(&conn, "del-test").unwrap();
        assert!(result.is_none());
    }
}

/// Initialize the SQLite database with the required schema.
///
/// On a fresh database the full current schema is created directly and
/// `PRAGMA user_version` is set to `migrate::CURRENT_SCHEMA_VERSION`.  On an
/// existing database, pending versioned migrations are applied transactionally
/// with an online backup taken before each step.
pub fn init_db(path: &str) -> AnyhowResult<Connection> {
    let mut conn = Connection::open(path)
        .with_context(|| format!("failed to open database at {path}"))?;

    migrate::init_or_migrate_db(&mut conn, path)
        .with_context(|| format!("failed to initialize/migrate database at {path}"))?;

    Ok(conn)
}

/// Store a complete system in the database with the given status.
///
/// Valid status values: `"fallow"`, `"candidate"`, `"homestar"`, `"discarded"`, `"galactic_seed"`.
pub fn store_system_with_status(conn: &Connection, system: &System, status: &str) -> SqlResult<i64> {
    conn.execute(
        "INSERT INTO systems (name, star_genome, entropy_pool, node_pubkey, nonce, spectral_class, orbital_slots, metallicity, x, y, z, status)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
        params![
            system.name,
            system.star.raw_genome.as_slice(),
            system.entropy_pool.as_slice(),
            system.node_pubkey.as_slice(),
            system.nonce.as_slice(),
            system.star.spectral_symbol,
            system.star.orbital_slots as i64,
            system.star.metallicity,
            system.position.x,
            system.position.y,
            system.position.z,
            status,
        ],
    )?;

    let system_id = conn.last_insert_rowid();

    for planet in &system.planets {
        conn.execute(
            "INSERT INTO planets (system_id, orbital_index, raw_genome, body_type, orbital_radius_au, surface_temp_avg, habitability_score)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                system_id,
                planet.orbital_index as i64,
                planet.raw_genome.as_slice(),
                planet.body_type.as_u8() as i64,
                planet.orbital_radius_au,
                planet.surface_temp_avg,
                planet.habitability_score as i64,
            ],
        )?;

        let planet_id = conn.last_insert_rowid();

        for moon in &planet.moons {
            conn.execute(
                "INSERT INTO moons (planet_id, orbital_index, raw_genome, mass_earth, surface_temp_avg)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    planet_id,
                    moon.orbital_index as i64,
                    moon.raw_genome.as_slice(),
                    moon.mass_earth,
                    moon.surface_temp_avg,
                ],
            )?;
        }

        // Store elements
        store_elements(conn, planet_id, "planet", &planet.elements)?;
    }

    Ok(system_id)
}

/// Store a complete system in the database (defaults to `"fallow"` status).
///
/// Kept for backward compatibility with existing callers and tests.
/// Prefer `store_system_with_status` for new code.
pub fn store_system(conn: &Connection, system: &System) -> SqlResult<i64> {
    store_system_with_status(conn, system, "fallow")
}


fn store_elements(conn: &Connection, body_id: i64, body_type: &str, elements: &[ElementPresence]) -> SqlResult<()> {
    for elem in elements {
        conn.execute(
            "INSERT INTO elements (body_id, body_type, element_id, present, abundance, accessibility, isotope_variant, state)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                body_id,
                body_type,
                elem.element_id as i64,
                elem.present as i64,
                elem.abundance as i64,
                elem.accessibility as i64,
                elem.isotope_variant as i64,
                &elem.state,
            ],
        )?;
    }
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Genesis state — attempt counter and last-attempt timestamp
// ─────────────────────────────────────────────────────────────────────────────

/// Return `(attempt_count, last_attempt_at)` from the single genesis_state row.
///
/// `last_attempt_at` is `None` when no attempt has been made yet (NULL in DB).
pub fn get_genesis_state(conn: &Connection) -> SqlResult<(i64, Option<i64>)> {
    conn.query_row(
        "SELECT attempt_count, last_attempt_at FROM genesis_state WHERE id = 1",
        [],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<i64>>(1)?)),
    )
}

/// Persist updated genesis state (attempt count + last attempt Unix timestamp).
pub fn update_genesis_state(
    conn: &Connection,
    attempt_count: i64,
    last_attempt_at: i64,
) -> SqlResult<()> {
    conn.execute(
        "UPDATE genesis_state SET attempt_count = ?1, last_attempt_at = ?2 WHERE id = 1",
        params![attempt_count, last_attempt_at],
    )?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Status-filtered queries
// ─────────────────────────────────────────────────────────────────────────────

/// List systems filtered by status.  Returns `(name, spectral_class, orbital_slots)` triples.
pub fn list_systems_by_status(
    conn: &Connection,
    status: &str,
) -> SqlResult<Vec<(String, String, u8)>> {
    let mut stmt = conn.prepare(
        "SELECT name, spectral_class, orbital_slots FROM systems WHERE status = ?1 ORDER BY name",
    )?;
    let rows = stmt.query_map([status], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? as u8,
        ))
    })?;
    rows.collect()
}

/// Load a system by name (without re-deriving).
pub fn load_system(conn: &Connection, name: &str) -> SqlResult<Option<System>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, star_genome, entropy_pool, node_pubkey, nonce, spectral_class, orbital_slots, metallicity, x, y, z
         FROM systems WHERE name = ?1"
    )?;

    let system_row = stmt.query_row([name], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Vec<u8>>(2)?,
            row.get::<_, Vec<u8>>(3)?,
            row.get::<_, Vec<u8>>(4)?,
            row.get::<_, Vec<u8>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, i64>(7)? as u8,
            row.get::<_, f64>(8)?,
            row.get::<_, f64>(9)?,
            row.get::<_, f64>(10)?,
            row.get::<_, f64>(11)?,
        ))
    });

    let (system_id, name, star_genome, entropy_pool, node_pubkey, nonce, _spectral, _orbital_slots, _metallicity, x, y, z) = match system_row {
        Ok(r) => r,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e),
    };

    let star = parse_star(&star_genome);
    let position = GalacticPosition { x, y, z, arm_index: 0, radius: 0.0 };

    // Load planets
    let mut planets = Vec::new();
    let mut planet_stmt = conn.prepare(
        "SELECT id, orbital_index, raw_genome, body_type, orbital_radius_au, surface_temp_avg, habitability_score
         FROM planets WHERE system_id = ?1 ORDER BY orbital_index"
    )?;
    let planet_rows = planet_stmt.query_map([system_id], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)? as u8,
            row.get::<_, Vec<u8>>(2)?,
            row.get::<_, i64>(3)? as u8,
            row.get::<_, f64>(4)?,
            row.get::<_, f64>(5)?,
            row.get::<_, i64>(6)? as u8,
        ))
    })?;

    for row in planet_rows {
        let (planet_id, orbital_index, raw_genome, body_type_u8, _orbital_radius, _surface_temp, _habitability) = row?;

        // Re-parse the planet from genome + star to restore all derived fields
        let parsed_planet = parse_planet(&raw_genome, orbital_index, &star);

        // Load moons — re-parse from genome to restore derived fields
        let mut moons = Vec::new();
        let mut moon_stmt = conn.prepare(
            "SELECT orbital_index, raw_genome, mass_earth, surface_temp_avg
             FROM moons WHERE planet_id = ?1 ORDER BY orbital_index"
        )?;
        let moon_rows = moon_stmt.query_map([planet_id], |row| {
            Ok((
                row.get::<_, i64>(0)? as u8,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, f64>(3)?,
            ))
        })?;
        for row in moon_rows {
            let (moon_idx, raw_genome, mass_earth, surface_temp_avg) = row?;
            let parsed_moon = parse_moon(&raw_genome, moon_idx, &parsed_planet.elements, parsed_planet.surface_temp_avg);
            moons.push(Moon {
                raw_genome,
                orbital_index: moon_idx,
                body_type: SubOrbitalBodyType::Moon,
                mass_earth,
                radius_earth: parsed_moon.radius_earth,
                surface_gravity: parsed_moon.surface_gravity,
                rotation_period_hours: parsed_moon.rotation_period_hours,
                tidally_locked: parsed_moon.tidally_locked,
                surface_temp_avg,
                tidal_heating: parsed_moon.tidal_heating,
                elements: parsed_moon.elements,
            });
        }

        planets.push(Planet {
            raw_genome,
            orbital_index,
            body_type: BodyType::from_u8(body_type_u8),
            orbital_radius_au: parsed_planet.orbital_radius_au,
            orbital_eccentricity: parsed_planet.orbital_eccentricity,
            orbital_period_days: parsed_planet.orbital_period_days,
            mass_earth: parsed_planet.mass_earth,
            radius_earth: parsed_planet.radius_earth,
            density_gcc: parsed_planet.density_gcc,
            surface_gravity: parsed_planet.surface_gravity,
            escape_velocity_kms: parsed_planet.escape_velocity_kms,
            rotation_period_hours: parsed_planet.rotation_period_hours,
            axial_tilt: parsed_planet.axial_tilt,
            magnetic_field: parsed_planet.magnetic_field,
            max_rings: parsed_planet.max_rings,
            sub_orbital_slots: parsed_planet.sub_orbital_slots,
            surface_temp_min: parsed_planet.surface_temp_min,
            surface_temp_max: parsed_planet.surface_temp_max,
            surface_temp_avg: parsed_planet.surface_temp_avg,
            core_temp: parsed_planet.core_temp,
            atmospheric_pressure: parsed_planet.atmospheric_pressure,
            greenhouse_factor: parsed_planet.greenhouse_factor,
            weather_severity: parsed_planet.weather_severity,
            albedo: parsed_planet.albedo,
            geological_activity: parsed_planet.geological_activity,
            terrain_roughness: parsed_planet.terrain_roughness,
            water_coverage: parsed_planet.water_coverage,
            ice_coverage: parsed_planet.ice_coverage,
            elements: parsed_planet.elements,
            habitability_score: parsed_planet.habitability_score,
            moons,
        });
    }

    Ok(Some(System {
        name,
        star,
        planets,
        node_pubkey,
        entropy_pool,
        nonce,
        position,
    }))
}

/// List all systems.
pub fn list_systems(conn: &Connection) -> SqlResult<Vec<(String, String, u8)>> {
    let mut stmt = conn.prepare("SELECT name, spectral_class, orbital_slots FROM systems ORDER BY name")?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)? as u8,
        ))
    })?;
    rows.collect()
}

/// Load raw verification data for a system, including planet genomes.
pub fn load_verification_data(conn: &Connection, name: &str) -> SqlResult<Option<(Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<(u8, Vec<u8>)>)>> {
    let mut stmt = conn.prepare(
        "SELECT star_genome, entropy_pool, node_pubkey, nonce FROM systems WHERE name = ?1"
    )?;
    let system_row = stmt.query_row([name], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, Vec<u8>>(2)?,
            row.get::<_, Vec<u8>>(3)?,
        ))
    });

    let (star_genome, entropy_pool, node_pubkey, nonce) = match system_row {
        Ok(r) => r,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e),
    };

    // Also load planet genomes for full verification
    let mut planet_genomes: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut planet_stmt = conn.prepare(
        "SELECT p.orbital_index, p.raw_genome
         FROM planets p
         JOIN systems s ON s.id = p.system_id
         WHERE s.name = ?1
         ORDER BY p.orbital_index"
    )?;
    let planet_rows = planet_stmt.query_map([name], |row| {
        Ok((
            row.get::<_, i64>(0)? as u8,
            row.get::<_, Vec<u8>>(1)?,
        ))
    })?;
    for row in planet_rows {
        planet_genomes.push(row?);
    }

    Ok(Some((star_genome, entropy_pool, node_pubkey, nonce, planet_genomes)))
}

/// Delete a system and all related data.
pub fn delete_system(conn: &Connection, name: &str) -> SqlResult<bool> {
    let rows = conn.execute("DELETE FROM systems WHERE name = ?1", [name])?;
    Ok(rows > 0)
}

// ─────────────────────────────────────────────────────────────────────────────
// Candidate lifecycle — keep / discard flows
// ─────────────────────────────────────────────────────────────────────────────

/// Update the status of a system by name.
/// Returns true if a row was updated (name found), false if no row matched.
pub fn update_system_status(conn: &Connection, name: &str, status: &str) -> SqlResult<bool> {
    let rows = conn.execute(
        "UPDATE systems SET status = ?1 WHERE name = ?2",
        params![status, name],
    )?;
    Ok(rows > 0)
}

/// Commit a candidate: rename it to `star_name` and set its `status`.
/// Only acts on a row whose current status is `'candidate'`.
/// Returns true if a row was updated.
pub fn commit_candidate(
    conn: &Connection,
    candidate_name: &str,
    star_name: &str,
    status: &str,
) -> SqlResult<bool> {
    let rows = conn.execute(
        "UPDATE systems
         SET name = ?1, status = ?2
         WHERE name = ?3 AND status = 'candidate'",
        params![
            star_name,
            status,
            candidate_name,
        ],
    )?;
    Ok(rows > 0)
}

/// Set all candidate systems (except `except_name`) to status `'discarded'`.
/// Returns the number of rows updated.
pub fn discard_all_other_candidates(conn: &Connection, except_name: &str) -> SqlResult<usize> {
    let rows = conn.execute(
        "UPDATE systems SET status = 'discarded' WHERE status = 'candidate' AND name != ?1",
        params![except_name],
    )?;
    Ok(rows)
}

/// Return true if a committed (homestar, fallow, or galactic_seed) system with this exact star
/// name already exists (case-insensitive comparison). Candidate and discarded systems are excluded
/// because their names are temporary labels ("Candidate N") and should not block registration.
/// `galactic_seed` systems are permanent bootstrap systems whose names are always protected.
pub fn check_star_name_taken(conn: &Connection, name: &str) -> SqlResult<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM systems WHERE LOWER(name) = LOWER(?1) AND status IN ('homestar', 'fallow', 'galactic_seed')",
        [name],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Return true if a homestar system with this species name already exists
/// (case-insensitive comparison).
pub fn check_species_name_taken(conn: &Connection, name: &str) -> SqlResult<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM systems WHERE LOWER(species_name) = LOWER(?1) AND status = 'homestar'",
        [name],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

// =============================================================================
// Phase 4: Genesis certificate storage (requester side)
// =============================================================================

/// Data for one provider's verification entry in a genesis certificate.
pub struct ProviderEntry {
    pub provider_pubkey: Vec<u8>,
    pub provider_index: u32,
    pub genome_hash: Vec<u8>,
    pub verification_signature: Option<Vec<u8>>,
    pub verified_at: Option<i64>,
}

/// Store a genesis certificate for the given system.
///
/// Returns the `genesis_certificates.id` for the inserted row.
/// TC-CERT-006: certificate is persisted alongside the system record.
#[allow(clippy::too_many_arguments)]
pub fn store_genesis_certificate(
    conn: &Connection,
    system_id: i64,
    genome: &[u8],
    nonce: &[u8],
    node_pubkey: &[u8],
    node_signature: Option<&[u8]>,
    cert_strength: &str,
    created_at: i64,
    providers: &[ProviderEntry],
) -> SqlResult<i64> {
    // Infer attestation status from the presence of a node signature.
    let status = if node_signature.is_some() { "verified" } else { "unverified-stale" };
    conn.execute(
        "INSERT OR REPLACE INTO genesis_certificates \
         (system_id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at, status) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            system_id,
            genome,
            nonce,
            node_pubkey,
            node_signature,
            cert_strength,
            created_at,
            status,
        ],
    )?;
    let cert_id = conn.last_insert_rowid();

    for p in providers {
        conn.execute(
            "INSERT INTO genesis_providers \
             (certificate_id, provider_pubkey, provider_index, genome_hash, verification_signature, verified_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                cert_id,
                p.provider_pubkey.as_slice(),
                p.provider_index as i64,
                p.genome_hash.as_slice(),
                p.verification_signature.as_deref(),
                p.verified_at,
            ],
        )?;
    }

    Ok(cert_id)
}

/// Load the genesis certificate for a system (if any).
///
/// Returns `None` if no certificate exists for the system.
pub fn load_genesis_certificate(
    conn: &Connection,
    system_id: i64,
) -> SqlResult<Option<serde_json::Value>> {
    let cert_row = conn.query_row(
        "SELECT id, genome, nonce, node_pubkey, node_signature, cert_strength, created_at \
         FROM genesis_certificates WHERE system_id = ?1",
        [system_id],
        |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, Vec<u8>>(3)?,
                row.get::<_, Option<Vec<u8>>>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, i64>(6)?,
            ))
        },
    );

    let (cert_id, genome, nonce, node_pubkey, node_sig, strength, created_at) = match cert_row {
        Ok(row) => row,
        Err(rusqlite::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e),
    };

    // Load providers.
    let mut stmt = conn.prepare(
        "SELECT provider_pubkey, provider_index, genome_hash, verification_signature, verified_at \
         FROM genesis_providers WHERE certificate_id = ?1 ORDER BY provider_index",
    )?;
    let providers: Vec<serde_json::Value> = stmt
        .query_map([cert_id], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, Vec<u8>>(2)?,
                row.get::<_, Option<Vec<u8>>>(3)?,
                row.get::<_, Option<i64>>(4)?,
            ))
        })?
        .filter_map(|r| r.ok())
        .map(|(pk, idx, gh, sig, ts)| {
            serde_json::json!({
                "provider_pubkey": hex::encode(&pk),
                "provider_index": idx,
                "genome_hash": hex::encode(&gh),
                "verification_signature": sig.as_deref().map(hex::encode),
                "verified_at": ts,
            })
        })
        .collect();

    Ok(Some(serde_json::json!({
        "genome": hex::encode(&genome),
        "nonce": hex::encode(&nonce),
        "node_pubkey": hex::encode(&node_pubkey),
        "node_signature": node_sig.as_deref().map(hex::encode),
        "cert_strength": strength,
        "created_at": created_at,
        "providers": providers,
    })))
}

// =============================================================================
// Phase 4: Entropy contributions (provider side)
// =============================================================================

/// Store a record of entropy this node contributed to another node's genesis.
///
/// TC-VER-005: Both the requester AND the provider must store the participation
/// record.  This is the provider's side.
/// TC-VER-006: stores `entropy_provided`, `provider_index`, and links to system via genome_hash.
pub fn store_entropy_contribution(
    conn: &Connection,
    genesis_request_id: &str,
    recipient_pubkey: &[u8],
    entropy_provided: &[u8],
    commit_hash: &[u8],
    my_pubkey: &[u8],
    created_at: i64,
) -> SqlResult<i64> {
    conn.execute(
        "INSERT OR IGNORE INTO entropy_contributions \
         (genesis_request_id, recipient_pubkey, entropy_provided, commit_hash, \
          my_pubkey, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            genesis_request_id,
            recipient_pubkey,
            entropy_provided,
            commit_hash,
            my_pubkey,
            created_at,
        ],
    )?;
    Ok(conn.last_insert_rowid())
}

/// Update a provider's contribution record after issuing a verification signature.
///
/// TC-VER-005 / TC-VER-006: persists the signature and system_ref (genome_hash).
pub fn update_entropy_contribution_verified(
    conn: &Connection,
    genesis_request_id: &str,
    provider_index: u32,
    genome_hash: &[u8],
    my_signature: &[u8],
) -> SqlResult<usize> {
    conn.execute(
        "UPDATE entropy_contributions \
         SET provider_index = ?1, genome_hash = ?2, verification_issued = 1, my_signature = ?3 \
         WHERE genesis_request_id = ?4",
        params![
            provider_index as i64,
            genome_hash,
            my_signature,
            genesis_request_id,
        ],
    )
}

/// Load the provider's stored entropy for a given genesis request.
///
/// Returns `(entropy_provided, my_pubkey)` or `None` if not found.
pub fn load_entropy_contribution(
    conn: &Connection,
    genesis_request_id: &str,
) -> SqlResult<Option<(Vec<u8>, Vec<u8>)>> {
    let result = conn.query_row(
        "SELECT entropy_provided, my_pubkey FROM entropy_contributions \
         WHERE genesis_request_id = ?1",
        [genesis_request_id],
        |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?)),
    );
    match result {
        Ok(pair) => Ok(Some(pair)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}
