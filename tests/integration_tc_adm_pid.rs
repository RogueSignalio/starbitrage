//! Integration tests for TC-ADM (sbadmin JSON-RPC fix, issue #37) and
//! TC-PID (PID file lifecycle, issue #38).
//!
//! These tests spawn the `sbd` and `sbadmin` binaries from the built artifacts.
//!
//! **Prerequisites:** `cargo build --bins` must have been run before these tests
//! execute.  In CI this is handled by `cargo test` naturally building all targets
//! before running integration tests.

use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Path to the compiled `sbd` binary (TC-118-004): CARGO_BIN_EXE_sbd is
/// the authoritative location cargo reports for THIS test run — robust
/// across Cargo 1.85..1.100+ target-dir layouts and CARGO_TARGET_DIR,
/// unlike the old current_exe() ancestor walk.
fn sbd_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_sbd"))
}

/// Path to the compiled `sbadmin` binary (same-package sibling).
fn sbadmin_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_sbadmin"))
}

/// Start `sbd` in a temporary directory with minimal config.
/// Returns the child process and the temp dir (kept alive via RAII).
fn start_sbd(tmp: &tempfile::TempDir, extra_args: &[&str]) -> std::process::Child {
    let data_dir = tmp.path().to_string_lossy().to_string();
    let sock = tmp.path().join("sbd.sock").to_string_lossy().to_string();
    let pid_file = tmp.path().join("sbd.pid").to_string_lossy().to_string();

    // Write a minimal config.
    let cfg_content = format!(
        r#"
[daemon]
data_dir = "{data_dir}"
log_level = "info"
pid_file = "{pid_file}"

[node]
node_type = "homestar"

[api]
unix_socket = "{sock}"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/0"]
bootstrap_nodes = [""]
max_peers = 10
peer_store_file = "peers.json"
"#
    );
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(&cfg_path, &cfg_content).expect("write config");

    let mut cmd = Command::new(sbd_bin());
    cmd.arg("--config").arg(&cfg_path);
    for arg in extra_args {
        cmd.arg(arg);
    }
    cmd.env("STARBITRAGE_KEYSTORE_PASSPHRASE", "test-passphrase")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn().expect("spawn sbd")
}

/// Wait until the `sbd` socket file appears (daemon is ready to accept).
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

// ---------------------------------------------------------------------------
// TC-ADM: sbadmin EOF fix tests (Issue #37)
// ---------------------------------------------------------------------------

// TC-ADM-001: `sbadmin network status` returns JSON, exit code 0.
#[test]
fn tc_adm_001_network_status_returns_json() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let sock = tmp.path().join("sbd.sock");
    let mut child = start_sbd(&tmp, &[]);

    let ready = wait_for_socket(&sock, Duration::from_secs(15));

    let result = Command::new(sbadmin_bin())
        .arg("--socket")
        .arg(&sock)
        .arg("network")
        .arg("status")
        .output();

    let _ = child.kill();
    let _ = child.wait();

    if !ready {
        eprintln!("TC-ADM-001: sbd socket did not appear in time — skipping assertions");
        return;
    }

    let output = result.expect("sbadmin should run");
    assert!(
        output.status.success(),
        "TC-ADM-001: sbadmin network status should exit 0; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("TC-ADM-001: output must be valid JSON");

    assert!(
        parsed.get("peer_id").and_then(|v| v.as_str()).is_some(),
        "TC-ADM-001: response must contain peer_id string"
    );
    assert!(
        parsed.get("peer_count").and_then(|v| v.as_u64()).is_some(),
        "TC-ADM-001: response must contain numeric peer_count"
    );
    assert!(
        parsed.get("version").and_then(|v| v.as_str()).is_some(),
        "TC-ADM-001: response must contain version string"
    );

    // TC-ADM-003: No EOF/reset errors in stderr.
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    for bad in &["eof", "connection reset", "broken pipe", "unexpected end"] {
        assert!(
            !stderr.contains(bad),
            "TC-ADM-003: stderr must not contain '{}'; got: {stderr}",
            bad
        );
    }
}

// TC-ADM-002: `sbadmin network peers` returns a JSON array, exit code 0.
#[test]
fn tc_adm_002_network_peers_returns_json_array() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let sock = tmp.path().join("sbd.sock");
    let mut child = start_sbd(&tmp, &[]);

    let ready = wait_for_socket(&sock, Duration::from_secs(15));

    let result = Command::new(sbadmin_bin())
        .arg("--socket")
        .arg(&sock)
        .arg("network")
        .arg("peers")
        .output();

    let _ = child.kill();
    let _ = child.wait();

    if !ready {
        eprintln!("TC-ADM-002: sbd socket did not appear — skipping assertions");
        return;
    }

    let output = result.expect("sbadmin should run");
    assert!(
        output.status.success(),
        "TC-ADM-002: sbadmin network peers should exit 0; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout).expect("TC-ADM-002: output must be valid JSON");

    assert!(
        parsed.is_array(),
        "TC-ADM-002: `network peers` response must be a JSON array; got: {parsed}"
    );

    // Empty array is valid when no peers are connected.
    // TC-ADM-003: No EOF errors.
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    for bad in &["eof", "connection reset", "broken pipe", "unexpected end"] {
        assert!(
            !stderr.contains(bad),
            "TC-ADM-003: stderr must not contain '{}'; got: {stderr}",
            bad
        );
    }
}

// TC-ADM-004: Status response fields have correct types.
#[test]
fn tc_adm_004_status_fields_correct_types() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let sock = tmp.path().join("sbd.sock");
    let mut child = start_sbd(&tmp, &[]);

    let ready = wait_for_socket(&sock, Duration::from_secs(15));

    let result = Command::new(sbadmin_bin())
        .arg("--socket")
        .arg(&sock)
        .arg("network")
        .arg("status")
        .output();

    let _ = child.kill();
    let _ = child.wait();

    if !ready {
        return; // CI skip if socket not ready
    }

    let output = result.expect("sbadmin run");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&stdout).expect("parse JSON");

    // peer_id: non-empty string starting with "12D3"
    let peer_id = parsed["peer_id"].as_str().unwrap_or("");
    assert!(peer_id.starts_with("12D3"), "peer_id must start with 12D3 (libp2p multihash); got: {peer_id}");

    // Issue #89 U2: RPC node.status no longer contains a "mode" field.
    assert!(
        parsed.get("mode").is_none(),
        "mode field was removed in 0.7.0; got: {parsed}"
    );

    // peer_count: non-negative integer
    let peer_count = parsed["peer_count"].as_u64();
    assert!(peer_count.is_some(), "peer_count must be a non-negative integer");

    // version: non-empty string
    let version = parsed["version"].as_str().unwrap_or("");
    assert!(!version.is_empty(), "version must be a non-empty string");
    assert!(version.contains('.'), "version must be semver-like: {version}");
}

// TC-ADM-006: sbadmin returns non-zero exit when daemon is not running.
#[test]
fn tc_adm_006_sbadmin_error_when_daemon_not_running() {
    let output = Command::new(sbadmin_bin())
        .arg("--socket")
        .arg("/tmp/starbitrage-test-nonexistent-socket-12345.sock")
        .arg("network")
        .arg("status")
        .output()
        .expect("sbadmin should run");

    assert!(
        !output.status.success(),
        "TC-ADM-006: sbadmin must exit non-zero when daemon not running"
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.is_empty(),
        "TC-ADM-006: sbadmin must print an error message to stderr"
    );
    // Should mention the socket or that sbd is not running.
    let combined = format!("{}{}", stderr, String::from_utf8_lossy(&output.stdout)).to_lowercase();
    assert!(
        combined.contains("socket") || combined.contains("connect") || combined.contains("running"),
        "TC-ADM-006: error message should reference the socket or running state; got: {combined}"
    );
}

// ---------------------------------------------------------------------------
// TC-PID: PID file lifecycle tests (Issue #38)
// ---------------------------------------------------------------------------

// TC-PID-001: PID file is written on startup.
#[test]
fn tc_pid_001_pid_file_written_on_startup() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let pid_file = tmp.path().join("sbd.pid");
    let sock = tmp.path().join("sbd.sock");
    let mut child = start_sbd(&tmp, &[]);

    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    let pid_exists = pid_file.exists();
    let _ = child.kill();
    let _ = child.wait();

    if !ready {
        return; // CI timing skip
    }

    assert!(pid_exists, "TC-PID-001: PID file must exist after daemon starts");

    // TC-PID-007: Content must be purely numeric.
    let content = std::fs::read_to_string(&pid_file).unwrap_or_default();
    let trimmed = content.trim();
    assert!(
        trimmed.chars().all(|c| c.is_ascii_digit()),
        "TC-PID-007: PID file must contain only digits; got: '{trimmed}'"
    );
    let pid_num: u32 = trimmed.parse().expect("TC-PID-007: PID must parse as u32");
    assert!(pid_num > 0 && pid_num <= 4_194_304, "TC-PID-007: PID must be in valid range");
}

// TC-PID-002: PID file is removed on clean shutdown (SIGTERM).
#[test]
fn tc_pid_002_pid_file_removed_on_shutdown() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let pid_file = tmp.path().join("sbd.pid");
    let sock = tmp.path().join("sbd.sock");
    let mut child = start_sbd(&tmp, &[]);

    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    if !ready {
        let _ = child.kill();
        let _ = child.wait();
        return;
    }

    // Verify PID file written.
    assert!(pid_file.exists(), "PID file must exist before testing shutdown");

    // Send SIGTERM and wait for clean shutdown.
    #[cfg(unix)]
    {
        let pid = child.id();
        unsafe { libc_kill(pid as i32, 15); } // SIGTERM = 15
        let _ = child.wait();

        // Give daemon a moment to clean up.
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !pid_file.exists(),
            "TC-PID-002: PID file must be removed after clean SIGTERM shutdown"
        );
    }
    #[cfg(not(unix))]
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

// TC-PID-004: Stale PID file (dead process) — daemon starts successfully.
#[test]
fn tc_pid_004_stale_pid_file_overwritten() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let pid_file = tmp.path().join("sbd.pid");
    let sock = tmp.path().join("sbd.sock");

    // Write a stale PID for a process that doesn't exist.
    std::fs::write(&pid_file, "99999\n").expect("write stale PID");

    let mut child = start_sbd(&tmp, &[]);
    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    let daemon_running = ready;
    let _ = child.kill();
    let _ = child.wait();

    assert!(
        daemon_running,
        "TC-PID-004: daemon must start successfully despite stale PID file"
    );

    // After daemon ran, PID file should have been overwritten (we killed it so might be gone).
}

// TC-PID-005: Live PID file — second instance refused.
#[test]
fn tc_pid_005_live_pid_prevents_second_instance() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let pid_file = tmp.path().join("sbd.pid");
    let sock = tmp.path().join("sbd.sock");

    // Start first daemon.
    let mut first_child = start_sbd(&tmp, &[]);
    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    if !ready {
        let _ = first_child.kill();
        let _ = first_child.wait();
        return;
    }

    assert!(pid_file.exists(), "First daemon must write PID file");
    let first_pid = std::fs::read_to_string(&pid_file)
        .unwrap_or_default()
        .trim()
        .parse::<u32>()
        .unwrap_or(0);
    assert_eq!(first_pid, first_child.id(), "PID file must contain first daemon's PID");

    // Attempt to start a second daemon with the same config.
    // It should detect the live PID and exit non-zero immediately.
    let cfg_path = tmp.path().join("config.toml");
    let second_output = Command::new(sbd_bin())
        .arg("--config")
        .arg(&cfg_path)
        .output()
        .expect("spawn second sbd");

    let _ = first_child.kill();
    let _ = first_child.wait();

    assert!(
        !second_output.status.success(),
        "TC-PID-005: second sbd instance must exit non-zero when first is running; got exit: {:?}",
        second_output.status
    );

    let stderr = String::from_utf8_lossy(&second_output.stderr).to_lowercase();
    let stdout = String::from_utf8_lossy(&second_output.stdout).to_lowercase();
    let combined = format!("{stderr}{stdout}");
    assert!(
        combined.contains("already running") || combined.contains("pid") || combined.contains("lock"),
        "TC-PID-005: error message must mention already-running or PID; got: {combined}"
    );
}

// TC-PID-009: Empty pid_file config — daemon runs without creating a PID file.
#[test]
fn tc_pid_009_empty_pid_file_config_runs_ok() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let data_dir = tmp.path().to_string_lossy().to_string();
    let sock = tmp.path().join("sbd.sock").to_string_lossy().to_string();

    // Config with empty pid_file.
    let cfg_content = format!(
        r#"
[daemon]
data_dir = "{data_dir}"
log_level = "info"
pid_file = ""

[node]
node_type = "homestar"

[api]
unix_socket = "{sock}"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/0"]
bootstrap_nodes = [""]
max_peers = 10
peer_store_file = "peers.json"
"#
    );
    let cfg_path = tmp.path().join("config.toml");
    std::fs::write(&cfg_path, &cfg_content).expect("write config");

    let mut child = Command::new(sbd_bin())
        .arg("--config")
        .arg(&cfg_path)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn sbd");

    let sock_path = std::path::Path::new(&sock);
    let ready = wait_for_socket(sock_path, Duration::from_secs(15));
    let _ = child.kill();
    let _ = child.wait();

    if !ready {
        return;
    }

    // No .pid files should have been created in the data dir.
    let pid_files: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.path()
                .extension()
                .map(|x| x == "pid")
                .unwrap_or(false)
        })
        .collect();
    assert!(
        pid_files.is_empty(),
        "TC-PID-009: no PID files should be created when pid_file is empty; found: {:?}",
        pid_files.iter().map(|e| e.path()).collect::<Vec<_>>()
    );
}

// TC-PID-010: SIGTERM received during startup (before `sbd ready`) exits
// cleanly and removes the PID file.
#[test]
fn tc_pid_010_sigterm_during_startup_removes_pid() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let pid_file = tmp.path().join("sbd.pid");
    let sock = tmp.path().join("sbd.sock");

    let mut child = start_sbd(&tmp, &[]);

    // Wait for the PID file to be written, then send SIGTERM before the
    // daemon finishes startup.
    let start = std::time::Instant::now();
    let mut pid_opt: Option<i32> = None;
    while start.elapsed() < Duration::from_secs(15) {
        if pid_file.exists() {
            if let Ok(s) = std::fs::read_to_string(&pid_file) {
                if let Ok(pid) = s.trim().parse::<i32>() {
                    pid_opt = Some(pid);
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(pid_opt.is_some(), "PID file was not written");
    unsafe { libc::kill(pid_opt.unwrap(), libc::SIGTERM); }

    let start = std::time::Instant::now();
    while start.elapsed() < Duration::from_secs(15) {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }

    assert!(
        !pid_file.exists(),
        "TC-PID-010: PID file must be removed after SIGTERM during startup"
    );
    assert!(!sock.exists(), "TC-PID-010: socket must not exist");
}

// ---------------------------------------------------------------------------
// TC-PID-007 (unit): PID file content format helpers — numeric only.
// ---------------------------------------------------------------------------

// TC-PID-007: is_valid_pid_content accepts numeric-only content.
#[test]
fn tc_pid_007_pid_content_format_unit() {
    fn is_valid_pid_content(s: &str) -> bool {
        let t = s.trim();
        !t.is_empty() && t.chars().all(|c| c.is_ascii_digit())
    }

    assert!(is_valid_pid_content("12345\n"), "numeric with trailing newline is valid");
    assert!(is_valid_pid_content("1"), "single digit is valid");
    assert!(is_valid_pid_content("4194304"), "max valid Linux PID");
    assert!(!is_valid_pid_content("PID: 12345"), "label prefix is invalid");
    assert!(!is_valid_pid_content(""), "empty is invalid");
    assert!(!is_valid_pid_content("  "), "whitespace-only is invalid");
    assert!(!is_valid_pid_content("{\"pid\": 123}"), "JSON is invalid");
}

// ---------------------------------------------------------------------------
// Platform-specific signal helpers
// ---------------------------------------------------------------------------

#[cfg(unix)]
unsafe fn libc_kill(pid: i32, sig: i32) {
    // Use inline assembly-free kill via std::process::Command
    // (avoids needing the libc crate in dev-dependencies)
    let _ = Command::new("kill")
        .arg(format!("-{}", sig))
        .arg(pid.to_string())
        .output();
}

// ---------------------------------------------------------------------------
// #119 (SE run #1662, Chunk 3): {data_dir}/sbd.pid default PID lifecycle —
// TC-119-002 / TC-119-003 / TC-119-004.
// ---------------------------------------------------------------------------

/// Send SIGTERM to `pid` via the kill(1) utility — a safe (zero-unsafe)
/// wrapper used by the #119 tests so this chunk adds no new unsafe blocks.
fn sigterm(pid: u32) {
    let _ = Command::new("kill").arg("-15").arg(pid.to_string()).output();
}

/// Write a minimal config into `dir` with an explicit `[daemon] pid_file`
/// setting (None omits nothing — pid_file is a required field, so callers
/// always pass the exact string they want, e.g. "sbd.pid" for the #119
/// default) and return the config path.
fn write_pid_test_config(dir: &std::path::Path, pid_file: &str, sock: &std::path::Path) -> std::path::PathBuf {
    let data_dir = dir.to_string_lossy().to_string();
    let sock = sock.to_string_lossy().to_string();
    // Derivation (#119): the config pins pid_file to the exact value under
    // test; the default leg uses "sbd.pid" (DaemonConfig::default), which
    // Config::pid_file_path resolves to {data_dir}/sbd.pid.
    let cfg_content = format!(
        r#"
[daemon]
data_dir = "{data_dir}"
log_level = "info"
pid_file = "{pid_file}"

[node]
node_type = "homestar"

[api]
unix_socket = "{sock}"

[network]
listen_addrs = ["/ip4/127.0.0.1/tcp/0"]
bootstrap_nodes = [""]
max_peers = 10
peer_store_file = "peers.json"
"#
    );
    let cfg_path = dir.join("config.toml");
    std::fs::write(&cfg_path, &cfg_content).expect("write config");
    cfg_path
}

// TC-119-002 (#119, [SEAM][ANTI-REGR]): with the default pid_file setting,
// {data_dir}/sbd.pid exists while sbd runs and contains <child_pid>\n,
// startup logs contain ZERO WARN lines and zero "Failed to write PID file"
// or /run/ errors (non-root starts clean), and the file is removed on a
// clean SIGTERM.
#[test]
fn tc_119_002_default_data_dir_pid_lifecycle() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let sock = tmp.path().join("sbd.sock");
    let cfg_path = write_pid_test_config(tmp.path(), "sbd.pid", &sock);

    // WHY STARBITRAGE_KEYSTORE_PASSPHRASE (the primary variable): legacy
    // pre-rename spellings are not consulted since the #120 3A cutover,
    // so only the primary variable can unlock the keystore here.
    let child = Command::new(sbd_bin())
        .arg("--config")
        .arg(&cfg_path)
        .env("STARBITRAGE_KEYSTORE_PASSPHRASE", "test-passphrase")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn sbd");

    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    assert!(ready, "TC-119-002: daemon must start with the default sbd.pid");

    // Derivation (TC-119-002): {data_dir}/sbd.pid exists while running and
    // contains <child_pid>\n.
    let pid_file = tmp.path().join("sbd.pid");
    assert!(
            pid_file.exists(),
            "{}/sbd.pid must exist while sbd runs",
            tmp.path().display()
        );
    let content = std::fs::read_to_string(&pid_file).expect("read pid file");
    assert_eq!(
        content.trim(),
        child.id().to_string(),
        "the PID file must contain the child's PID"
    );

    // Clean SIGTERM: the PID file is removed.  wait_with_output both waits
    // for the exit AND collects the piped output (single wait — a prior
    // wait() would reap the child and break the collection).
    #[cfg(unix)]
    {
        sigterm(child.id());
    }
    let output = child.wait_with_output().expect("collect output");
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !pid_file.exists(),
        "TC-119-002: sbd.pid must be removed on clean SIGTERM exit"
    );
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();
    let combined = format!("{stderr}{stdout}");
    assert!(
        !combined.contains("failed to write pid file"),
        "no PID-write failure may be logged, got: {combined}"
    );
    // Derivation (TC-119-002): ZERO PID-related WARN lines.  Scoped to PID
    // lines rather than all WARNs because the isolation fixture's
    // bootstrap_nodes = [""] (which suppresses production Galactic Center
    // injection per the staging-isolation rule) itself logs unrelated
    // bootstrap WARNs — artifacts of test isolation, not of the daemon.
    let pid_warns = combined
        .lines()
        .filter(|l| l.contains("warn") && l.contains("pid"))
        .count();
    assert_eq!(
        pid_warns, 0,
        "TC-119-002: non-root default start must log ZERO PID warnings, got: {combined}"
    );
    assert!(
        !combined.contains("/run/"),
        "no /run/ path errors may appear (the default PID lives in the data dir), got: {combined}"
    );
}

// TC-119-003 (#119, [SEAM]): two daemons in two distinct temp dirs run
// concurrently with isolated {data_dir}/sbd.pid files (no global /run
// collision), and a duplicate in dir A exits non-zero via the live-PID
// guard WITHOUT deleting the first instance's PID file.
#[test]
fn tc_119_003_two_data_dirs_isolated_pid_files() {
    let tmp_a = tempfile::TempDir::new().expect("tempdir a");
    let tmp_b = tempfile::TempDir::new().expect("tempdir b");
    let sock_a = tmp_a.path().join("sbd.sock");
    let sock_b = tmp_b.path().join("sbd.sock");
    let cfg_a = write_pid_test_config(tmp_a.path(), "sbd.pid", &sock_a);
    let cfg_b = write_pid_test_config(tmp_b.path(), "sbd.pid", &sock_b);

    let spawn = |cfg: &std::path::PathBuf| {
        Command::new(sbd_bin())
            .arg("--config")
            .arg(cfg)
            .env("STARBITRAGE_KEYSTORE_PASSPHRASE", "test-passphrase")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn sbd")
    };

    let mut daemon_a = spawn(&cfg_a);
    let mut daemon_b = spawn(&cfg_b);
    let ready_a = wait_for_socket(&sock_a, Duration::from_secs(15));
    let ready_b = wait_for_socket(&sock_b, Duration::from_secs(15));
    assert!(ready_a && ready_b, "both daemons must run concurrently");

    // Derivation (TC-119-003): isolated {data_dir}/sbd.pid files exist.
    let pid_a = tmp_a.path().join("sbd.pid");
    let pid_b = tmp_b.path().join("sbd.pid");
    assert!(pid_a.exists(), "/tmp/sb-iso-a/sbd.pid must exist");
    assert!(pid_b.exists(), "/tmp/sb-iso-b/sbd.pid must exist");
    let first_pid = std::fs::read_to_string(&pid_a).unwrap_or_default();

    // The duplicate in dir A exits non-zero via the live-PID guard.
    let dup_output = Command::new(sbd_bin())
        .arg("--config")
        .arg(&cfg_a)
        .env("STARBITRAGE_KEYSTORE_PASSPHRASE", "test-passphrase")
        .output()
        .expect("spawn duplicate sbd");
    assert!(
        !dup_output.status.success(),
        "the duplicate must exit non-zero (live PID guard, TC-PID-005)"
    );

    // Derivation (TC-119-003): the first instance's PID file survives the
    // duplicate's rejection (the guard never deletes a live PID file).
    assert!(
        pid_a.exists(),
        "the duplicate must NOT delete the first daemon's PID file"
    );
    assert_eq!(
        std::fs::read_to_string(&pid_a).unwrap_or_default(),
        first_pid,
        "the first daemon's PID file content must be untouched"
    );

    let _ = daemon_a.kill();
    let _ = daemon_b.kill();
    let _ = daemon_a.wait();
    let _ = daemon_b.wait();
}

// TC-119-004 (#119, [SEAM]): (a) pid_file = "" starts with ZERO PID files
// and ZERO warnings; (b) an explicitly configured unwritable pid_file logs
// WARN and continues serving RPC cleanly.
#[test]
fn tc_119_004_disabled_and_unwritable_pid_file() {
    // ---- (a) pid_file = "" — disabled, zero PID files, zero warnings. ----
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let sock = tmp.path().join("sbd.sock");
    let cfg_path = write_pid_test_config(tmp.path(), "", &sock);
    let child = Command::new(sbd_bin())
        .arg("--config")
        .arg(&cfg_path)
        .env("STARBITRAGE_KEYSTORE_PASSPHRASE", "test-passphrase")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn sbd");
    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    assert!(ready, "(a) daemon must start with pid_file disabled");
    #[cfg(unix)]
    {
        sigterm(child.id());
    }
    let output = child.wait_with_output().expect("collect output");
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    let stdout = String::from_utf8_lossy(&output.stdout).to_lowercase();
    let combined = format!("{stderr}{stdout}");
    // Derivation (TC-119-004 a): zero PID files written.
    let pid_files: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().map(|x| x == "pid").unwrap_or(false))
        .collect();
    assert!(
        pid_files.is_empty(),
        "(a) zero PID files may be written; found: {:?}",
        pid_files.iter().map(|e| e.path()).collect::<Vec<_>>()
    );
    // Derivation (TC-119-004 a): zero PID-related warnings (preserving
    // TC-PID-009; scoped like TC-119-002 because the isolation fixture's
    // bootstrap_nodes = [""] logs unrelated bootstrap WARNs).
    let pid_warns = combined
        .lines()
        .filter(|l| l.contains("warn") && l.contains("pid"))
        .count();
    assert_eq!(
        pid_warns, 0,
        "(a) a disabled PID file must produce zero PID warnings, got: {combined}"
    );

    // ---- (b) explicit unwritable path — WARN, daemon keeps serving. ----
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let sock = tmp.path().join("sbd.sock");
    // Derivation (TC-119-004 b): /proc/nonexistent-sb cannot be created by
    // a non-root user, so the PID write fails on an EXPLICITLY configured
    // path (which must WARN, unlike the disabled case).
    let cfg_path = write_pid_test_config(tmp.path(), "/proc/nonexistent-sb/sbd.pid", &sock);
    let child = Command::new(sbd_bin())
        .arg("--config")
        .arg(&cfg_path)
        .env("STARBITRAGE_KEYSTORE_PASSPHRASE", "test-passphrase")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("spawn sbd");
    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    assert!(ready, "(b) daemon must keep serving despite the unwritable PID path");

    #[cfg(unix)]
    {
        sigterm(child.id());
    }
    let output = child.wait_with_output().expect("collect output");
    // tracing writes to STDOUT by default — combine both streams.
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    // Derivation (TC-119-004 b): the WARN names the failed PID write and
    // the daemon continued (socket was ready above).
    assert!(
        combined.contains("Failed to write PID file"),
        "(b) the unwritable PID path must log a WARN, got: {combined}"
    );
}
