//! Integration tests for `sbd --init-config` (Issue #89 U8).

use std::path::PathBuf;
use std::process::Command;

/// Path to the compiled `sbd` binary (TC-118-004): CARGO_BIN_EXE_sbd is
/// the authoritative location cargo reports for THIS test run — robust
/// across Cargo 1.85..1.100+ target-dir layouts and CARGO_TARGET_DIR,
/// unlike the old current_exe() ancestor walk.
fn sbd_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_sbd"))
}

/// TC-88-025: `sbd --init-config` writes a complete config without touching
/// the keystore.
#[test]
fn tc_88_025_init_config_writes_complete_config() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .output()
        .expect("spawn sbd --init-config");

    assert!(
        output.status.success(),
        "sbd --init-config failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(cfg_path.exists(), "config file was not created");

    let content = std::fs::read_to_string(&cfg_path).expect("read config");
    assert!(content.contains("[daemon]"), "[daemon] section missing");
    assert!(content.contains("[node]"), "[node] section missing");
    assert!(content.contains("[api]"), "[api] section missing");
    assert!(content.contains("[network]"), "[network] section missing");
    assert!(
        content.contains("[reputation]"),
        "[reputation] section missing"
    );

    // budget_mbps is commented out by default.
    assert!(
        content.contains("# budget_mbps = 100"),
        "default budget_mbps comment missing"
    );
}

/// TC-88-026: the `--init-config` output round-trips through the real
/// `Config::load()` validator.
#[test]
fn tc_88_026_init_config_round_trips_through_load() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .output()
        .expect("spawn sbd --init-config");
    assert!(output.status.success(), "sbd --init-config failed");

    let cfg = starbitrage::daemon::config::Config::load(&cfg_path).expect("config should load");
    assert!(cfg.validate().is_ok(), "generated config should validate");
}

/// `--init-config --budget-mbps=N` uncomments and sets the value.
#[test]
fn tc_88_025b_init_config_with_budget() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .arg("--budget-mbps=42")
        .output()
        .expect("spawn sbd --init-config");
    assert!(output.status.success(), "sbd --init-config --budget-mbps failed");

    let content = std::fs::read_to_string(&cfg_path).expect("read config");
    assert!(
        content.contains("budget_mbps = 42"),
        "budget_mbps was not set correctly:\n{content}"
    );
    assert!(
        !content.contains("# budget_mbps = 100"),
        "default budget_mbps comment should be replaced"
    );

    let cfg = starbitrage::daemon::config::Config::load(&cfg_path).expect("load config");
    assert_eq!(cfg.network.budget_mbps, Some(42.0));
}

/// `--init-config --data-dir=D` sets the daemon data_dir.
#[test]
fn tc_88_025c_init_config_with_data_dir() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");
    let data_dir = tmp.path().join("custom-data");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .arg("--data-dir")
        .arg(&data_dir)
        .output()
        .expect("spawn sbd --init-config");
    assert!(output.status.success(), "sbd --init-config --data-dir failed");

    let content = std::fs::read_to_string(&cfg_path).expect("read config");
    let expected = format!(r#"data_dir = "{}""#, data_dir.to_string_lossy());
    assert!(
        content.contains(&expected),
        "data_dir was not set correctly:\n{content}"
    );
}

/// `--init-config` refuses to overwrite an existing config without `--force`.
#[test]
fn tc_88_025d_init_config_refuses_overwrite() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(&cfg_path, "[daemon]\ndata_dir = \"/tmp\"\n").expect("seed config");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .output()
        .expect("spawn sbd --init-config");

    assert!(
        !output.status.success(),
        "sbd --init-config should fail when config exists"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("config file already exists"),
        "expected overwrite error; got: {stderr}"
    );
    assert!(
        stderr.contains("--force"),
        "expected --force hint; got: {stderr}"
    );
}

/// `--init-config --force` overwrites an existing config.
#[test]
fn tc_88_025e_init_config_force_overwrite() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(&cfg_path, "[daemon]\ndata_dir = \"/tmp\"\n").expect("seed config");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--force")
        .arg("--config")
        .arg(&cfg_path)
        .output()
        .expect("spawn sbd --init-config");
    assert!(output.status.success(), "sbd --init-config --force failed");

    let content = std::fs::read_to_string(&cfg_path).expect("read config");
    assert!(content.contains("[reputation]"), "config was not overwritten");
}

/// `sbd --init-config --budget-mbps=0` is rejected and leaves no config file.
#[test]
fn tc_89_093_init_config_rejects_zero_budget() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .arg("--budget-mbps=0")
        .output()
        .expect("spawn sbd --init-config");

    assert!(
        !output.status.success(),
        "zero budget should be rejected"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("budget_mbps") || stderr.contains("greater than"),
        "expected budget rejection; got: {stderr}"
    );
    assert!(!cfg_path.exists(), "failed init-config must not leave a config file behind");
}

/// `sbd --init-config --budget-mbps=nan` is rejected and leaves no config file.
#[test]
fn tc_89_093b_init_config_rejects_nan_budget() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .arg("--budget-mbps=nan")
        .output()
        .expect("spawn sbd --init-config");

    assert!(!output.status.success(), "nan budget should be rejected");
    assert!(!cfg_path.exists(), "failed init-config must not leave a config file behind");
}

/// `sbd --init-config --budget-mbps=-1` is rejected and leaves no config file.
#[test]
fn tc_89_093c_init_config_rejects_negative_budget() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .arg("--budget-mbps=-1")
        .output()
        .expect("spawn sbd --init-config");

    assert!(!output.status.success(), "negative budget should be rejected");
    assert!(!cfg_path.exists(), "failed init-config must not leave a config file behind");
}

/// After a rejected --init-config, a retry with a valid value succeeds.
#[test]
fn tc_89_093d_init_config_retry_after_rejection_succeeds() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");

    let bad = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .arg("--budget-mbps=0")
        .output()
        .expect("spawn sbd --init-config");
    assert!(!bad.status.success(), "bad budget should be rejected");
    assert!(!cfg_path.exists(), "failed init-config must not leave a config file");

    let good = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .arg("--budget-mbps=42")
        .output()
        .expect("spawn sbd --init-config retry");
    assert!(good.status.success(), "retry with valid budget should succeed: {}", String::from_utf8_lossy(&good.stderr));
    assert!(cfg_path.exists(), "retry should create the config file");

    let content = std::fs::read_to_string(&cfg_path).expect("read config");
    assert!(content.contains("budget_mbps = 42"), "valid retry should set budget");
}

/// TC-111-084 [SEAM] (SE run #1636, issue #111): `sbd --init-config` writes a
/// config that documents all five new 0.8.0 `[network]` keys plus the NAT-safe
/// 20/100 keepalive defaults, loads through the real `Config::load()`, and a
/// subsequent `0.8.0` migration is a no-op (`inserted_keys` empty, file mtime
/// unchanged) because every key is already present.
#[test]
fn tc_111_084_init_config_includes_new_keys_and_migration_is_noop() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg_path = tmp.path().join("config.toml");

    let output = Command::new(sbd_bin())
        .arg("--init-config")
        .arg("--config")
        .arg(&cfg_path)
        .output()
        .expect("spawn sbd --init-config");
    assert!(
        output.status.success(),
        "sbd --init-config failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(cfg_path.exists(), "config file was not created");

    let content = std::fs::read_to_string(&cfg_path).expect("read config");
    // Derivation: the five issue #111 defaults are 3 / [] / 5 / 10 / 32, and
    // the NAT-safe keepalive defaults are 20 s (below 30-60 s NAT idle
    // timeouts) / 100 s (5 x 20, preserving the #79 5-missed-Pong ratio).
    for entry in [
        "max_relay_reservations = 3",
        "external_addrs = []",
        "relayed_circuit_idle_secs = 5",
        "inbound_handshake_timeout_secs = 10",
        "max_pending_pre_handshake = 32",
        "keepalive_interval_secs = 20",
        "idle_close_threshold_secs = 100",
    ] {
        assert!(
            content.contains(entry),
            "generated config must document `{entry}`; got:\n{content}"
        );
    }

    // The generated file must round-trip through the real loader + validator.
    let cfg = starbitrage::daemon::config::Config::load(&cfg_path)
        .expect("generated config should load");
    assert!(cfg.validate().is_ok(), "generated config should validate");
    assert_eq!(cfg.network.max_relay_reservations, 3);
    assert!(cfg.network.external_addrs.is_empty());
    assert_eq!(cfg.network.relayed_circuit_idle_secs, 5);
    assert_eq!(cfg.network.inbound_handshake_timeout_secs, 10);
    assert_eq!(cfg.network.max_pending_pre_handshake, 32);
    assert_eq!(cfg.network.keepalive_interval_secs, 20);
    assert_eq!(cfg.network.idle_close_threshold_secs, 100);

    // Subsequent 0.8.0 migration is a no-op: nothing inserted, file untouched.
    let mtime_before = std::fs::metadata(&cfg_path)
        .expect("metadata")
        .modified()
        .expect("mtime");
    std::thread::sleep(std::time::Duration::from_millis(50));

    let report = starbitrage::daemon::migration::apply_config_migration_with_report(
        &cfg_path,
        "0.8.0",
    )
    .expect("migration should succeed");
    assert!(
        report.inserted_keys.is_empty(),
        "migration after --init-config must insert nothing; got: {:?}",
        report.inserted_keys
    );

    let mtime_after = std::fs::metadata(&cfg_path)
        .expect("metadata")
        .modified()
        .expect("mtime");
    assert_eq!(
        mtime_before, mtime_after,
        "file must be untouched when no migration is needed"
    );
}
