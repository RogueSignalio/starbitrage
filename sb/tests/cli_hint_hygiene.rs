//! CLI integration tests for issue #31 (SE run #1715, Chunk 2 — TC-031-001):
//! every user-facing `sb system ...` hint string must reference the `sb`
//! binary — zero legacy pre-0.9 two-letter CLI prefix hints.
//!
//! All six previously stale hint sites in `sb/src/main.rs` are exercised
//! against an isolated mock Unix-socket JSON-RPC server (or, for the
//! `system add` removal path, with no server at all since it exits before
//! any RPC):
//!
//!   1. `sb system add <name>` — non-zero exit, removal hint on stderr.
//!   2. `sb system generate` (async, no `--wait`) — poll hint on stdout.
//!   3. `sb system candidates` (empty) — first-candidate hint on stdout.
//!   4. `sb system list` (empty AND non-empty) — empty + show-detail hints.
//!   5. `sb system discard <id>` (last candidate) — regenerate hint.
//!
//! Every captured stdout/stderr stream is additionally asserted to carry
//! zero legacy two-letter CLI subcommand hint substrings (the pre-0.9
//! binary prefix followed by `system` / `node` / `init`).  The legacy
//! needles are assembled at runtime via `concat!("t", "w")` so this
//! file's own source never carries the legacy token literally (mirroring
//! the `tc_112_011` zero-exclusion branding hygiene in the root package).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The `sb` binary built by the test run.
const SB_BIN: &str = env!("CARGO_BIN_EXE_sb");

/// The legacy pre-0.9 two-letter CLI binary prefix, assembled at runtime so
/// this file's source carries no bare legacy literal.
fn legacy_cli_prefix() -> &'static str {
    concat!("t", "w")
}

/// Assert `output` (a captured stdout or stderr stream) carries zero legacy
/// `<prefix> system|node|init` CLI subcommand hints (TC-031-001 outcome 6).
fn assert_zero_legacy_hints(label: &str, output: &str) {
    for sub in ["system", "node", "init"] {
        let legacy_hint = format!("{} {}", legacy_cli_prefix(), sub);
        assert!(
            !output.contains(&legacy_hint),
            "{label} must contain zero legacy '{legacy_hint}' hints: {output}"
        );
    }
}

/// Spawn a mock JSON-RPC 2.0 server on a temp Unix socket, routing each
/// request by its `method` field to the first matching canned `result`.
///
/// The listener is bound BEFORE the accept loop is spawned (no startup
/// race), and connections are handled sequentially — each `sb` RPC is a
/// single newline-terminated request answered with a single
/// newline-terminated response.
fn spawn_mock_rpc(routes: Vec<(&'static str, serde_json::Value)>) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let sock = tmp.path().join("sbd.sock");
    let listener = tokio::net::UnixListener::bind(&sock).expect("bind mock socket");
    let sock_out = sock.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            // Read one newline-terminated request, route by method, respond.
            let mut buf = vec![0u8; 4096];
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let method = serde_json::from_str::<serde_json::Value>(req.trim())
                .ok()
                .and_then(|v| {
                    v.get("method")
                        .and_then(|m| m.as_str())
                        .map(|s| s.to_string())
                })
                .unwrap_or_default();
            let response = match routes.iter().find(|(m, _)| *m == method) {
                Some((_, result)) => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": result,
                }),
                None => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "error": {"code": -32601, "message": "Method not found"},
                }),
            };
            let payload = format!("{}\n", response);
            let _ = stream.write_all(payload.as_bytes()).await;
        }
    });
    (tmp, sock_out)
}

/// Run the built `sb` binary with `--socket <sock>` (when given) plus
/// `args`, capturing stdout and stderr.
fn run_sb(sock: Option<&Path>, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(SB_BIN);
    if let Some(s) = sock {
        cmd.args(["--socket", &s.to_string_lossy()]);
    }
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn sb")
}

// TC-031-001 (1): `sb system add Sol` exits non-zero and its stderr
// removal hint references `sb system generate` / `sb system keep` — never
// the legacy two-letter prefix.
#[tokio::test(flavor = "multi_thread")]
async fn tc_031_001_system_add_removal_hint_references_sb() {
    // `system add` exits before any RPC — no server needed.
    let out = run_sb(None, &["system", "add", "Sol"]);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        !out.status.success(),
        "system add must exit non-zero, got {}",
        out.status.code().map(|c| c.to_string()).unwrap_or_else(|| "<signal>".into())
    );
    assert!(
        stderr.contains("'sb system add' has been removed in Phase 4"),
        "system add stderr must carry the sb system add removal hint: {stderr}"
    );
    assert!(
        stderr.contains("'sb system generate'"),
        "system add stderr must hint sb system generate: {stderr}"
    );
    assert!(
        stderr.contains("'sb system keep'"),
        "system add stderr must hint sb system keep: {stderr}"
    );
    assert_zero_legacy_hints("system add stderr", &stderr);
    assert_zero_legacy_hints("system add stdout", &stdout);
}

// TC-031-001 (2): `sb system generate` without `--wait` against a
// multi-peer mock returning `status: "collecting_entropy"` /
// `request_id: "req-42"` prints the async poll hint referencing
// `sb system status`.
#[tokio::test(flavor = "multi_thread")]
async fn tc_031_001_system_generate_async_poll_hint_references_sb() {
    let (_tmp, sock) = spawn_mock_rpc(vec![(
        "genesis.generate",
        serde_json::json!({
            "request_id": "req-42",
            "status": "collecting_entropy",
        }),
    )]);
    let out = run_sb(Some(&sock), &["system", "generate"]);
    assert!(
        out.status.success(),
        "system generate (async) must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        stdout.contains("Genesis started. Request ID: req-42"),
        "generate stdout must carry the request id: {stdout}"
    );
    assert!(
        stdout.contains("Poll with: sb system status req-42"),
        "generate stdout must hint sb system status: {stdout}"
    );
    assert_zero_legacy_hints("generate stdout", &stdout);
}

// TC-031-001 (3): `sb system candidates` with zero candidates prints the
// first-candidate hint referencing `sb system generate` (both the
// `SystemCommands::Candidates` handler path and the
// `print_candidates_table` empty path).
#[tokio::test(flavor = "multi_thread")]
async fn tc_031_001_system_candidates_empty_hint_references_sb() {
    let (_tmp, sock) = spawn_mock_rpc(vec![(
        "genesis.candidates",
        serde_json::json!({"candidates": []}),
    )]);
    let out = run_sb(Some(&sock), &["system", "candidates"]);
    assert!(
        out.status.success(),
        "system candidates must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        stdout.contains("No candidate systems found."),
        "candidates stdout must carry the empty message: {stdout}"
    );
    assert!(
        stdout.contains("Run `sb system generate` to create your first candidate."),
        "candidates stdout must hint sb system generate: {stdout}"
    );
    assert_zero_legacy_hints("candidates stdout", &stdout);
}

// TC-031-001 (4): `sb system list` prints `No systems found.` when empty
// and the `sb system show <name>` detail hint when non-empty.
#[tokio::test(flavor = "multi_thread")]
async fn tc_031_001_system_list_empty_and_nonempty_hints_reference_sb() {
    // Empty list.
    let (_tmp, sock) = spawn_mock_rpc(vec![(
        "genesis.candidates",
        serde_json::json!({"candidates": []}),
    )]);
    let out = run_sb(Some(&sock), &["system", "list"]);
    assert!(
        out.status.success(),
        "system list (empty) must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        stdout.contains("No systems found."),
        "list stdout must carry the empty message: {stdout}"
    );
    assert_zero_legacy_hints("list (empty) stdout", &stdout);
    drop((_tmp, sock));

    // Non-empty list: one committed system renders the table plus the
    // `sb system show <name>` detail hint.
    let (_tmp2, sock2) = spawn_mock_rpc(vec![(
        "genesis.candidates",
        serde_json::json!({"candidates": [{
            "id": 7,
            "name": "Aurelia",
            "spectral_class": "G2V",
            "orbital_slots": 6,
            "status": "committed",
            "notable_resources": "iron",
        }]}),
    )]);
    let out = run_sb(Some(&sock2), &["system", "list"]);
    assert!(
        out.status.success(),
        "system list (non-empty) must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        stdout.contains("Use `sb system show <name>` for full system details."),
        "list stdout must hint sb system show: {stdout}"
    );
    assert_zero_legacy_hints("list (non-empty) stdout", &stdout);
}

// TC-031-001 (5): `sb system discard 1` discarding the LAST remaining
// candidate prints the regenerate hint referencing `sb system generate`.
#[tokio::test(flavor = "multi_thread")]
async fn tc_031_001_system_discard_last_candidate_hint_references_sb() {
    // `resolve_candidate_id("1")` parses the numeric id directly (no RPC);
    // then genesis.discard succeeds and the follow-up candidates query
    // reports zero remaining candidates.
    let (_tmp, sock) = spawn_mock_rpc(vec![
        ("genesis.discard", serde_json::json!({})),
        ("genesis.candidates", serde_json::json!({"candidates": []})),
    ]);
    let out = run_sb(Some(&sock), &["system", "discard", "1"]);
    assert!(
        out.status.success(),
        "system discard must exit 0: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        stdout.contains("Candidate '1' discarded."),
        "discard stdout must confirm the discard: {stdout}"
    );
    assert!(
        stdout
            .contains("No candidates remain. Use `sb system generate` to create new candidates."),
        "discard stdout must hint sb system generate: {stdout}"
    );
    assert_zero_legacy_hints("discard stdout", &stdout);
}
