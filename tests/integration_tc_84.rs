//! Integration tests for issue #84 — encrypted keystore passphrase supply and
//! startup policy checks.
//!
//! These tests exercise the `sbd` binary directly so that environment variable
//! and TTY/non-TTY behaviour is observed in a realistic process context.
//!
//! Note: `tracing_subscriber::fmt()` writes to stdout by default, so daemon
//! logs are captured from stdout; `anyhow` errors are captured from stderr.

#![cfg(unix)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

#[cfg(unix)]
fn graceful_kill(child: &mut std::process::Child) {
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
}

#[cfg(not(unix))]
fn graceful_kill(child: &mut std::process::Child) {
    let _ = child.kill();
}

fn wait_for_exit(child: &mut std::process::Child, timeout: Duration) -> std::io::Result<()> {
    let start = std::time::Instant::now();
    while start.elapsed() < timeout {
        match child.try_wait()? {
            Some(_) => return Ok(()),
            None => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    let _ = child.kill();
    child.wait()?;
    Ok(())
}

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

fn write_config(data_dir: &std::path::Path) -> PathBuf {
    let cfg_path = data_dir.join("config.toml");
    let pid_file = data_dir.join("sbd.pid");
    let sock = data_dir.join("sbd.sock");
    let cfg = format!(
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
bootstrap_nodes = []
max_peers = 10
peer_store_file = "peers.json"
"#,
        data_dir.to_string_lossy(),
        pid_file.to_string_lossy(),
        sock.to_string_lossy()
    );
    fs::write(&cfg_path, cfg).expect("write config");
    cfg_path
}

fn run_sbd(
    cfg: &std::path::Path,
    envs: &[(&str, &str)],
    stdin: Stdio,
) -> std::process::Output {
    let mut cmd = Command::new(sbd_bin());
    cmd.arg("--config").arg(cfg)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Clear any ambient passphrase variables to avoid test cross-talk, then
    // apply the requested values.
    // #120 3A re-baseline: clear the STARBITRAGE_* variables to avoid test
    // cross-talk (legacy spellings are no longer consulted).
    cmd.env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE");
    cmd.env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE");
    cmd.env_remove("CREDENTIALS_DIRECTORY");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.output().expect("spawn sbd")
}

/// Spawn `sbd` for a long-running test, writing its stdout and stderr to files
/// so the pipe buffer can never block the daemon before we read it.
fn spawn_sbd(
    cfg: &std::path::Path,
    envs: &[(&str, &str)],
    stdout_path: &Path,
    stderr_path: &Path,
) -> std::process::Child {
    let stdout_file = std::fs::File::create(stdout_path).expect("create stdout capture file");
    let stderr_file = std::fs::File::create(stderr_path).expect("create stderr capture file");
    let mut cmd = Command::new(sbd_bin());
    cmd.arg("--config").arg(cfg)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file));
    // #120 3A re-baseline: clear the STARBITRAGE_* variables to avoid test
    // cross-talk (legacy spellings are no longer consulted).
    cmd.env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE");
    cmd.env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE");
    cmd.env_remove("CREDENTIALS_DIRECTORY");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    cmd.spawn().expect("spawn sbd")
}

/// Spawn `sbd` inside a pseudo-terminal via `script(1)` so stdin looks like a
/// TTY.  Returns the `script` child and its stdin handle (the caller should
/// write the passphrase to it).  Output is recorded to `tty_output_path`;
/// `script`'s own stderr is recorded to `script_stderr_path`.
fn spawn_sbd_tty(
    cfg: &std::path::Path,
    envs: &[(&str, &str)],
    tty_output_path: &Path,
    script_stderr_path: &Path,
) -> (std::process::Child, std::process::ChildStdin) {
    let cmd_str = format!("{} --config {}", sbd_bin().display(), cfg.display());
    let stderr_file = std::fs::File::create(script_stderr_path).expect("create script stderr file");
    let mut cmd = Command::new("script");
    cmd.arg("-q")
        .arg("-c")
        .arg(&cmd_str)
        .arg(tty_output_path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file));
    // #120 3A re-baseline: clear the STARBITRAGE_* variables to avoid test
    // cross-talk (legacy spellings are no longer consulted).
    cmd.env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE");
    cmd.env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE");
    cmd.env_remove("CREDENTIALS_DIRECTORY");
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn script");
    let stdin = child.stdin.take().expect("script stdin");
    (child, stdin)
}

/// Read a TTY output file, stripping the "Script started/done" banner lines.
fn read_tty_output(path: &Path) -> String {
    let raw = fs::read_to_string(path).unwrap_or_default();
    raw.lines()
        .filter(|line| {
            !line.starts_with("Script started on")
                && !line.starts_with("Script done on")
                && !line.contains("<not executed on terminal>")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// TC-84-011: env var absent + non-interactive → fail closed.
#[test]
fn tc_84_011_absent_env_noninteractive_fails_closed() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());

    let output = run_sbd(&cfg, &[], Stdio::null());
    assert!(!output.status.success(), "daemon should exit non-zero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    // Re-baselined (#112 A3): the fail-closed error names the PRIMARY
    // STARBITRAGE_KEYSTORE_PASSPHRASE variable.
    assert!(
        stderr.contains("STARBITRAGE_KEYSTORE_PASSPHRASE"),
        "stderr should name the expected env var; got: {}",
        stderr
    );
}

// TC-84-013: env var present but empty + non-interactive → fail closed.
#[test]
fn tc_84_013_empty_env_noninteractive_fails_closed() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());

    let output = run_sbd(&cfg, &[("STARBITRAGE_KEYSTORE_PASSPHRASE", "")], Stdio::null());
    assert!(!output.status.success(), "daemon should exit non-zero");
    let stderr = String::from_utf8_lossy(&output.stderr);
    // Re-baselined (#112 A3): the fail-closed error names the PRIMARY
    // variable; the deprecated fixture value (empty) counts as unset.
    assert!(
        stderr.contains("STARBITRAGE_KEYSTORE_PASSPHRASE"),
        "stderr should name the expected env var; got: {}",
        stderr
    );
}

// TC-84-016: env var present with real passphrase → non-interactive success.
#[test]
fn tc_84_016_real_env_noninteractive_succeeds() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());
    let sock = tmp.path().join("sbd.sock");
    let stdout_path = tmp.path().join("sbd.stdout");
    let stderr_path = tmp.path().join("sbd.stderr");

    let mut child = spawn_sbd(
        &cfg,
        &[("STARBITRAGE_KEYSTORE_PASSPHRASE", "real-passphrase-84-016")],
        &stdout_path,
        &stderr_path,
    );

    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    if ready {
        std::thread::sleep(Duration::from_millis(200));
    }
    graceful_kill(&mut child);
    let _ = wait_for_exit(&mut child, Duration::from_secs(5));
    let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
    assert!(
        ready,
        "daemon socket did not appear; stdout: {} stderr: {}",
        stdout, stderr
    );
    assert!(
        !stdout.contains("real-passphrase-84-016"),
        "passphrase must not appear in daemon stdout"
    );
    assert!(
        !stderr.contains("real-passphrase-84-016"),
        "passphrase must not appear in daemon stderr"
    );
}

// TC-84-017: passphrase value never appears in logs, error messages, or panic output.
#[test]
fn tc_84_017_passphrase_not_logged() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());

    // First start with the correct passphrase to create an encrypted keyfile.
    let correct = "correct-passphrase-not-logged";
    {
        let stdout_path = tmp.path().join("sbd.stdout");
        let stderr_path = tmp.path().join("sbd.stderr");
        let mut child = spawn_sbd(
            &cfg,
            &[("STARBITRAGE_KEYSTORE_PASSPHRASE", correct)],
            &stdout_path,
            &stderr_path,
        );
        let sock = tmp.path().join("sbd.sock");
        let ready = wait_for_socket(&sock, Duration::from_secs(15));
        assert!(ready, "precondition: daemon should start with correct passphrase");
        graceful_kill(&mut child);
        let _ = wait_for_exit(&mut child, Duration::from_secs(5));
    }

    // Now restart with a wrong passphrase; capture stderr (anyhow errors) and
    // stdout (tracing logs).
    let output = run_sbd(
        &cfg,
        &[("STARBITRAGE_KEYSTORE_PASSPHRASE", "wrong-passphrase")],
        Stdio::null(),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!output.status.success());
    assert!(
        !stderr.contains(correct),
        "stderr must not contain the real passphrase; got: {}",
        stderr
    );
    assert!(
        !stdout.contains(correct),
        "stdout logs must not contain the real passphrase; got: {}",
        stdout
    );

    // Also trigger a malformed-keyfile path and ensure the passphrase still
    // does not leak.  We corrupt the keyfile JSON and restart with a fresh
    // (different) passphrase.
    let keyfile = tmp.path().join("node_keyfile.json");
    fs::write(&keyfile, b"{this is not valid json").expect("corrupt keyfile");
    let second_passphrase = "second-passphrase-check";
    let output2 = run_sbd(
        &cfg,
        &[("STARBITRAGE_KEYSTORE_PASSPHRASE", second_passphrase)],
        Stdio::null(),
    );
    let stderr2 = String::from_utf8_lossy(&output2.stderr);
    let stdout2 = String::from_utf8_lossy(&output2.stdout);
    assert!(
        !stderr2.contains(second_passphrase),
        "stderr must not contain passphrase on malformed keyfile; got: {}",
        stderr2
    );
    assert!(
        !stderr2.contains(correct),
        "stderr must not contain original passphrase; got: {}",
        stderr2
    );
    assert!(
        !stdout2.contains(second_passphrase),
        "stdout must not contain passphrase on malformed keyfile; got: {}",
        stdout2
    );
    assert!(
        !stdout2.contains(correct),
        "stdout must not contain original passphrase; got: {}",
        stdout2
    );
}

// TC-84-019: 0644 passphrase file warns but daemon boots.
#[test]
fn tc_84_019_permissive_passphrase_file_warns_only() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());
    let sock = tmp.path().join("sbd.sock");
    let stdout_path = tmp.path().join("sbd.stdout");
    let stderr_path = tmp.path().join("sbd.stderr");

    let passphrase_file = tmp.path().join("keystore.pass");
    fs::write(&passphrase_file, "passphrase-for-019\n").unwrap();
    let mut perms = fs::metadata(&passphrase_file).unwrap().permissions();
    perms.set_mode(0o644);
    fs::set_permissions(&passphrase_file, perms).unwrap();

    let mut child = spawn_sbd(
        &cfg,
        &[
            ("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE", &passphrase_file.to_string_lossy()),
        ],
        &stdout_path,
        &stderr_path,
    );

    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    if ready {
        std::thread::sleep(Duration::from_millis(200));
    }
    graceful_kill(&mut child);
    let _ = wait_for_exit(&mut child, Duration::from_secs(5));
    let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
    assert!(ready, "daemon should boot despite 0644 passphrase file; stdout: {} stderr: {}", stdout, stderr);
    assert!(
        stdout.to_lowercase().contains("insecure")
            || stdout.to_lowercase().contains("world-readable")
            || stdout.to_lowercase().contains("permissions"),
        "expected permission warning on stdout; got: {}",
        stdout
    );
    assert!(
        !stdout.contains("passphrase-for-019"),
        "passphrase value must not appear in warning output"
    );
    assert!(
        !stderr.contains("passphrase-for-019"),
        "passphrase value must not appear in stderr"
    );
}

// TC-84-020: 0666 passphrase file warns but daemon boots.
#[test]
fn tc_84_020_world_writable_passphrase_file_warns_only() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());
    let sock = tmp.path().join("sbd.sock");
    let stdout_path = tmp.path().join("sbd.stdout");
    let stderr_path = tmp.path().join("sbd.stderr");

    let passphrase_file = tmp.path().join("keystore.pass");
    fs::write(&passphrase_file, "passphrase-for-020\n").unwrap();
    let mut perms = fs::metadata(&passphrase_file).unwrap().permissions();
    perms.set_mode(0o666);
    fs::set_permissions(&passphrase_file, perms).unwrap();

    let mut child = spawn_sbd(
        &cfg,
        &[
            ("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE", &passphrase_file.to_string_lossy()),
        ],
        &stdout_path,
        &stderr_path,
    );

    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    if ready {
        std::thread::sleep(Duration::from_millis(200));
    }
    graceful_kill(&mut child);
    let _ = wait_for_exit(&mut child, Duration::from_secs(5));
    let stdout = fs::read_to_string(&stdout_path).unwrap_or_default();
    let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
    assert!(ready, "daemon should boot despite 0666 passphrase file; stdout: {} stderr: {}", stdout, stderr);
    assert!(
        stdout.to_lowercase().contains("insecure")
            || stdout.to_lowercase().contains("world-writable")
            || stdout.to_lowercase().contains("world-readable")
            || stdout.to_lowercase().contains("permissions"),
        "expected permission warning on stdout; got: {}",
        stdout
    );
    assert!(
        !stdout.contains("passphrase-for-020"),
        "passphrase value must not appear in warning output"
    );
    assert!(
        !stderr.contains("passphrase-for-020"),
        "passphrase value must not appear in stderr"
    );
}

// TC-84-021: 0600 passphrase file but empty value → daemon still fails closed.
#[test]
fn tc_84_021_good_permissions_missing_secret_fails_closed() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());

    let passphrase_file = tmp.path().join("keystore.pass");
    fs::write(&passphrase_file, "").unwrap();
    let mut perms = fs::metadata(&passphrase_file).unwrap().permissions();
    perms.set_mode(0o600);
    fs::set_permissions(&passphrase_file, perms).unwrap();

    let output = run_sbd(
        &cfg,
        &[
            ("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE", &passphrase_file.to_string_lossy()),
        ],
        Stdio::null(),
    );
    assert!(!output.status.success(), "daemon should fail when passphrase file is empty");
}

// TC-84-012: env var absent + interactive TTY → prompt fallback.
#[test]
fn tc_84_012_absent_env_tty_prompts() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());
    let sock = tmp.path().join("sbd.sock");
    let pid_file = tmp.path().join("sbd.pid");
    let tty_output = tmp.path().join("tty.out");
    let script_stderr_path = tmp.path().join("script.stderr");

    let (mut child, mut stdin) = spawn_sbd_tty(&cfg, &[], &tty_output, &script_stderr_path);
    writeln!(stdin, "tty-passphrase-84-012").expect("send passphrase to TTY");
    // Drop stdin so the pipe is closed after the write; script still holds the
    // read end and will deliver the line to sbd's TTY.
    drop(stdin);

    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    if ready {
        // Send SIGTERM to the daemon (via its PID file) so `script` can flush
        // the typescript before exiting.  Killing `script` directly leaves the
        // output file empty.
        let pid_str = fs::read_to_string(&pid_file).unwrap_or_default();
        if let Ok(pid) = pid_str.trim().parse::<i32>() {
            unsafe { libc::kill(pid, libc::SIGTERM); }
        }
    }
    let _ = wait_for_exit(&mut child, Duration::from_secs(5));

    let tty_text = read_tty_output(&tty_output);
    assert!(
        ready,
        "daemon socket did not appear; tty output: {}",
        tty_text
    );
    assert!(
        tty_text.contains("Enter STARBITRAGE_KEYSTORE_PASSPHRASE:"),
        "expected interactive prompt; got: {}",
        tty_text
    );
    assert!(
        tty_text.contains("sbd ready"),
        "expected daemon to become ready; got: {}",
        tty_text
    );
}

// TC-84-014: env var present but empty + interactive TTY → treated as unset,
// falls through to prompt (never accepted as a literal empty passphrase).
#[test]
fn tc_84_014_empty_env_tty_prompts() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());
    let sock = tmp.path().join("sbd.sock");
    let pid_file = tmp.path().join("sbd.pid");
    let tty_output = tmp.path().join("tty.out");
    let script_stderr_path = tmp.path().join("script.stderr");

    let (mut child, mut stdin) = spawn_sbd_tty(
        &cfg,
        &[("STARBITRAGE_KEYSTORE_PASSPHRASE", "")],
        &tty_output,
        &script_stderr_path,
    );
    writeln!(stdin, "tty-passphrase-84-014").expect("send passphrase to TTY");
    drop(stdin);

    let ready = wait_for_socket(&sock, Duration::from_secs(15));
    if ready {
        let pid_str = fs::read_to_string(&pid_file).unwrap_or_default();
        if let Ok(pid) = pid_str.trim().parse::<i32>() {
            unsafe { libc::kill(pid, libc::SIGTERM); }
        }
    }
    let _ = wait_for_exit(&mut child, Duration::from_secs(5));

    let tty_text = read_tty_output(&tty_output);
    assert!(
        ready,
        "daemon socket did not appear; tty output: {}",
        tty_text
    );
    assert!(
        tty_text.contains("Enter STARBITRAGE_KEYSTORE_PASSPHRASE:"),
        "expected interactive prompt; got: {}",
        tty_text
    );
    assert!(
        tty_text.contains("sbd ready"),
        "expected daemon to become ready; got: {}",
        tty_text
    );
}

// TC-84-022: Ctrl-C at the interactive TTY prompt exits promptly and leaves
// no PID file behind.  We use an actual TTY (via `script`) and send SIGINT
// directly to sbd while it is blocking in `rpassword::prompt_password`.
#[test]
fn tc_84_022_sigint_at_tty_prompt_cleans_pid_file() {
    let tmp = tempfile::TempDir::new().expect("tempdir");
    let cfg = write_config(tmp.path());
    let sock = tmp.path().join("sbd.sock");
    let pid_file = tmp.path().join("sbd.pid");
    let tty_output = tmp.path().join("tty.out");
    let script_stderr_path = tmp.path().join("script.stderr");

    let cmd_str = format!("{} --config {}", sbd_bin().display(), cfg.display());
    let stderr_file = fs::File::create(&script_stderr_path).expect("create script stderr file");
    let mut cmd = Command::new("script");
    cmd.arg("-q")
        .arg("-c")
        .arg(&cmd_str)
        .arg(&tty_output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::from(stderr_file));
    // #120 3A re-baseline: clear the STARBITRAGE_* variables to avoid test
    // cross-talk (legacy spellings are no longer consulted).
    cmd.env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE");
    cmd.env_remove("STARBITRAGE_KEYSTORE_PASSPHRASE_FILE");
    cmd.env_remove("CREDENTIALS_DIRECTORY");
    let mut child = cmd.spawn().expect("spawn script");

    // Wait for the PID file to be written.
    let start = std::time::Instant::now();
    let mut sbd_pid: Option<i32> = None;
    while start.elapsed() < Duration::from_secs(10) {
        if pid_file.exists() {
            if let Ok(s) = fs::read_to_string(&pid_file) {
                if let Ok(pid) = s.trim().parse::<i32>() {
                    sbd_pid = Some(pid);
                    break;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(sbd_pid.is_some(), "PID file was not written");

    // Give the TTY a moment to enter the prompt, then send SIGINT directly to
    // sbd.  The signal wakes rpassword and causes sbd to report
    // EINTR/interrupted.
    std::thread::sleep(Duration::from_millis(500));
    unsafe { libc::kill(sbd_pid.unwrap(), libc::SIGINT); }

    let _ = wait_for_exit(&mut child, Duration::from_secs(5));

    assert!(
        !pid_file.exists(),
        "PID file must be removed after SIGINT at prompt"
    );
    assert!(!sock.exists(), "socket must not exist");
}
