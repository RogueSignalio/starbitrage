//! Integration seam test for TC-83-003: migrations run automatically at real
//! daemon startup before any other DB access.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

/// Path to the compiled `sbd` binary (TC-118-004): CARGO_BIN_EXE_sbd is
/// the authoritative location cargo reports for THIS test run — robust
/// across Cargo 1.85..1.100+ target-dir layouts and CARGO_TARGET_DIR,
/// unlike the old current_exe() ancestor walk.
fn sbd_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_sbd"))
}

fn wait_for_socket(sock: &std::path::Path, max_wait: Duration) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < max_wait {
        if sock.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// TC-83-003 `[SEAM]`: starting `sbd` with a database at an older schema
/// version automatically runs migrations before any application query.
#[test]
fn tc_83_003_migration_runs_at_daemon_startup() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let data_dir = tmp.path();
    let db_path = data_dir.join("starbitrage.db");
    let sock = data_dir.join("sbd.sock");
    let pid_file = data_dir.join("sbd.pid");

    // Create a database that looks like it predates the migration machinery:
    // no schema_migrations table and PRAGMA user_version = 0.  A single
    // pre-existing table is enough to make init_or_migrate_db take the
    // migration path rather than the fresh-DB fast path.
    {
        let conn = rusqlite::Connection::open(&db_path).expect("open pre-migration db");
        conn.execute("CREATE TABLE preexisting (id INTEGER)", [])
            .expect("create preexisting table");
        conn.pragma_update(None, "user_version", 0)
            .expect("set user_version to 0");
    }

    // Minimal daemon config.
    let cfg_content = format!(
        r#"
[daemon]
data_dir = "{}"
log_level = "info"
pid_file = "{}"

[node]
node_type = "homestar"

[api]
unix_socket = "{}"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/0"]
bootstrap_nodes = [""]
max_peers = 10
peer_store_file = "peers.json"
"#,
        data_dir.to_string_lossy(),
        pid_file.to_string_lossy(),
        sock.to_string_lossy()
    );
    let cfg_path = data_dir.join("config.toml");
    std::fs::write(&cfg_path, &cfg_content).expect("write config");

    let mut child = Command::new(sbd_bin())
        .arg("--config")
        .arg(&cfg_path)
        .env("STARBITRAGE_KEYSTORE_PASSPHRASE", "tc-83-003-passphrase")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn sbd");

    let ready = wait_for_socket(&sock, Duration::from_secs(10));
    let _ = child.kill();
    let _ = child.wait();

    assert!(ready, "sbd socket did not appear; daemon failed to start");

    // After startup the DB must have been migrated to the current version.
    let conn = rusqlite::Connection::open(&db_path).expect("open db after startup");
    let version: i32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .expect("read user_version");
    assert!(
        version > 0,
        "expected daemon startup to migrate DB from v0; got user_version={}",
        version
    );

    let audit_exists: bool = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
            [],
            |row| row.get::<_, i32>(0),
        )
        .expect("query schema_migrations")
        > 0;
    assert!(
        audit_exists,
        "schema_migrations audit table should exist after daemon startup migration"
    );
}
