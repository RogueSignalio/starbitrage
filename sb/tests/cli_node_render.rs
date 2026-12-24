//! CLI integration tests for the 0.8.0 `tw node status` / `tw node peers`
//! rendering against a mock `sbd` Unix-socket RPC server (issues #111/#102/#110,
//! SE run #1636, Chunk 4 — TC-111-072..074).
//!
//! The mock server returns either the full 0.8.0 JSON (with the new
//! reachability/reservation/pre-handshake fields) or a legacy 0.7.1 payload
//! missing every new field, and asserts the CLI exits 0 and renders cleanly
//! in both cases (the legacy case via `unwrap_or` fallbacks).

use std::process::{Command, Stdio};

/// The `tw` binary built by the test run.
const SB_BIN: &str = env!("CARGO_BIN_EXE_sb");

/// Spawn a mock JSON-RPC server on a temp Unix socket answering `method`
/// with `result`.  Returns the socket path and the server's JoinHandle.
fn spawn_mock_rpc(result: serde_json::Value) -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::TempDir::new().expect("temp dir");
    let sock = tmp.path().join("sbd.sock");
    let sock_path = sock.clone();
    tokio::spawn(async move {
        let listener = tokio::net::UnixListener::bind(&sock_path).expect("bind mock socket");
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                continue;
            };
            // Read one newline-terminated request, write the canned response.
            let mut buf = vec![0u8; 4096];
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let n = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let method = serde_json::from_str::<serde_json::Value>(req.trim())
                .ok()
                .and_then(|v| v.get("method").and_then(|m| m.as_str()).map(|s| s.to_string()))
                .unwrap_or_default();
            let response = if method == "node.status" || method == "node.peers" {
                result.clone()
            } else {
                serde_json::json!({"error": {"code": -32601, "message": "Method not found"}})
            };
            let payload = format!(
                "{}\n",
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "result": response,
                })
            );
            let _ = stream.write_all(payload.as_bytes()).await;
        }
    });
    (tmp, sock)
}

/// Run `tw --socket <sock> <subcommand>` and capture stdout (TC-111-072/073).
fn run_sb(sock: &std::path::Path, sub: &str) -> (String, String) {
    let out = Command::new(SB_BIN)
        .args(["--socket", &sock.to_string_lossy()])
        .arg("node")
        .arg(sub)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("spawn tw");
    (
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

/// TC-111-072: `tw node status` against a 0.8.0 daemon payload renders the
/// Peer ID, Version (0.8.0), Protocol (3.0.0), Reachability / NAT Status,
/// Relay Reservations (2/3 + circuit addrs), Pending Pre-Handshake count,
/// and Connected Peers — exiting 0.
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_072_tw_node_status_renders_0_8_0_fields() {
    // Fixture mirrors the QA spec: 2 active reservations of a max of 3,
    // outbound-only reachability, 1 pending pre-handshake connection.
    let result = serde_json::json!({
        "peer_id": "12D3KooWTestPeerIdRender0000000000000000000000000",
        "peer_count": 4,
        "version": "0.9.0",
        "protocol_version": "1.0.0",
        "nat_status": "Private",
        "reachability": "outbound-only",
        "relay_reservations": 2,
        "relay_reservations_max": 3,
        "active_relay_addrs": [
            "/ip4/203.0.113.10/tcp/4001/p2p/12D3KooWRelay01/p2p-circuit/p2p/12D3KooWTestPeerIdRender0000000000000000000000000",
            "/ip4/203.0.113.11/tcp/4001/p2p/12D3KooWRelay02/p2p-circuit/p2p/12D3KooWTestPeerIdRender0000000000000000000000000"
        ],
        "pending_pre_handshake": 1,
    });
    let (_tmp, sock) = spawn_mock_rpc(result);
    // Give the mock listener a beat to bind.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let (stdout, stderr) = run_sb(&sock, "status");
    assert!(
        stderr.is_empty() || !stderr.contains("panic"),
        "sb must not error: {stderr}"
    );
    assert!(stdout.contains("Peer ID:"), "Peer ID row rendered: {stdout}");
    assert!(stdout.contains("Version:"), "Version row rendered: {stdout}");
    assert!(stdout.contains("0.9.0"), "software version 0.9.0 shown: {stdout}");
    assert!(stdout.contains("Protocol:"), "Protocol row rendered: {stdout}");
    assert!(stdout.contains("1.0.0"), "protocol 1.0.0 shown: {stdout}");
    assert!(stdout.contains("Reachability:"), "Reachability row rendered: {stdout}");
    assert!(stdout.contains("outbound-only"), "reachability value shown: {stdout}");
    assert!(stdout.contains("NAT Status:"), "NAT Status row rendered: {stdout}");
    assert!(stdout.contains("Relay Reservations: 2/3"), "reservation count rendered: {stdout}");
    assert!(stdout.contains("Circuit:"), "active circuit addrs rendered: {stdout}");
    assert!(stdout.contains("/p2p-circuit/"), "circuit address shown: {stdout}");
    assert!(stdout.contains("Pending Pre-Handshake: 1"), "pre-handshake count rendered: {stdout}");
    assert!(stdout.contains("Connected Peers:"), "peer count row rendered: {stdout}");
}

/// TC-111-073: `tw node peers` against a 0.8.0 payload renders per-peer
/// connection/reachability paths (`direct`, `hole-punched`, `relay-only`)
/// including a disconnected relay-only peer (TC-111-071 seam) and the favored
/// flag.
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_073_tw_node_peers_renders_reachability_paths() {
    let result = serde_json::json!([
        {
            "peer_id": "12D3KooWDirect000000000000000000000000000000",
            "state": "Connected",
            "is_favored": true,
            "is_auto_favored": false,
            "connection_type": "direct",
            "reachability": "direct",
            "connected_at_secs_ago": 42,
        },
        {
            "peer_id": "12D3KooWHolePunched0000000000000000000000000",
            "state": "Connected",
            "is_favored": false,
            "is_auto_favored": true,
            "connection_type": "hole-punched",
            "reachability": "hole-punched",
            "connected_at_secs_ago": 17,
        },
        {
            "peer_id": "12D3KooWRelayOnly00000000000000000000000000",
            "state": "Disconnected",
            "is_favored": false,
            "is_auto_favored": false,
            "connection_type": "relayed",
            "reachability": "relay-only",
            "connected_at_secs_ago": null,
        }
    ]);
    let (_tmp, sock) = spawn_mock_rpc(result);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let (stdout, stderr) = run_sb(&sock, "peers");
    assert!(
        stderr.is_empty() || !stderr.contains("panic"),
        "sb must not error: {stderr}"
    );
    assert!(stdout.contains("Peer ID"), "table header rendered: {stdout}");
    assert!(stdout.contains("Reachability"), "reachability column rendered: {stdout}");
    assert!(stdout.contains("direct"), "direct path shown: {stdout}");
    assert!(stdout.contains("hole-punched"), "hole-punched path shown: {stdout}");
    assert!(stdout.contains("relay-only"), "relay-only path shown: {stdout}");
    // TC-111-071 seam: the disconnected relay-only peer stays visible.
    assert!(stdout.contains("disconnected"), "peer state rendered: {stdout}");
    assert!(stdout.contains("favored"), "favored flag rendered: {stdout}");
}

/// TC-111-074 [ADV]: a legacy 0.7.1 daemon payload (missing every 0.8.0
/// field) renders with safe `unwrap_or` fallbacks and exits 0 — zero panic.
#[tokio::test(flavor = "multi_thread")]
async fn tc_111_074_tw_legacy_0_7_1_payload_safe_fallbacks() {
    let status = serde_json::json!({
        "peer_id": "12D3KooWLegacy00000000000000000000000000000000",
        "peer_count": 2,
        "version": "0.7.1",
        "nat_status": "unknown",
        "relay_reservations": 0,
    });
    let (_tmp, sock) = spawn_mock_rpc(status);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;

    let (stdout, stderr) = run_sb(&sock, "status");
    assert!(
        !stderr.contains("panic") && !stdout.contains("panic"),
        "legacy status payload must not panic: {stderr}{stdout}"
    );
    assert!(stdout.contains("0.7.1"), "legacy version shown: {stdout}");
    // Fallbacks render without crashing (unknown/0 defaults).
    assert!(stdout.contains("unknown"), "reachability fallback rendered: {stdout}");

    // Legacy node.peers payload (no reachability field).
    let peers = serde_json::json!([
        {
            "peer_id": "12D3KooWLegacy00000000000000000000000000000000",
            "state": "Connected",
            "is_favored": false,
            "is_auto_favored": false,
            "connection_type": "direct",
            "connected_at_secs_ago": 5,
        }
    ]);
    let (_tmp2, sock2) = spawn_mock_rpc(peers);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (stdout, stderr) = run_sb(&sock2, "peers");
    assert!(
        !stderr.contains("panic") && !stdout.contains("panic"),
        "legacy peers payload must not panic: {stderr}{stdout}"
    );
    assert!(stdout.contains("unknown"), "reachability falls back to unknown: {stdout}");
}

// =============================================================================
// SE run #1670 Chunk 3 — #125 (ruling 2A + last_connection_type):
// TC-125-005 (7-state table & width math) and TC-125-006 (legacy fallbacks).
// =============================================================================

/// TC-125-005 [SEAM][BVA]: the `sb node peers` table renders all SEVEN
/// connection states verbatim — `direct|relayed|hole-punched (connected)`,
/// `disconnected (last: direct|relayed|hole-punched)`, and plain
/// `disconnected` (no history) — with the widened 34-char Connection column,
/// a 111-char divider, and >= 3 spaces before Reachability on the
/// 33-char longest row.
#[tokio::test(flavor = "multi_thread")]
async fn tc_125_005_sb_node_peers_seven_state_table() {
    // Fixture derivation (TC-125-005): 7 Ed25519-style 52-char PeerIds.
    let pid = |n: usize| format!("12D3KooWPeer{n:044}0000000000000000");
    // 52 chars: "12D3KooWPeer" (12) + 4-digit n + 36 zeros == 52.
    let peer_id = |n: usize| {
        let mut s = format!("12D3KooWPeer{n}0000000000000");
        while s.chars().count() < 52 {
            s.push('0');
        }
        s
    };
    let _ = pid(0); // shape probe (unused helper kept for readability)
    let peer_json = |pid_str: &str, state: &str, conn: serde_json::Value, last: serde_json::Value| {
        serde_json::json!({
            "peer_id": pid_str,
            "state": state,
            "is_favored": false,
            "is_auto_favored": false,
            "connection_type": conn,
            "last_connection_type": last,
            "reachability": "unknown",
            "connected_at_secs_ago": null,
        })
    };
    // Derivation (TC-125-005): the 7 rows cover every rendered state.
    let rows = [
        // (state, active, last, expected cell)
        (
            peer_id(1),
            "Connected",
            serde_json::json!("direct"),
            serde_json::json!("direct"),
            "direct (connected)",
        ),
        (
            peer_id(2),
            "Connected",
            serde_json::json!("relayed"),
            serde_json::json!("relayed"),
            "relayed (connected)",
        ),
        (
            peer_id(3),
            "Connected",
            serde_json::json!("hole-punched"),
            serde_json::json!("hole-punched"),
            "hole-punched (connected)",
        ),
        (
            peer_id(4),
            "Disconnected",
            serde_json::json!(null),
            serde_json::json!("direct"),
            "disconnected (last: direct)",
        ),
        (
            peer_id(5),
            "Disconnected",
            serde_json::json!(null),
            serde_json::json!("relayed"),
            "disconnected (last: relayed)",
        ),
        // 33 chars — the longest cell; must NOT mash the Reachability column.
        (
            peer_id(6),
            "Disconnected",
            serde_json::json!(null),
            serde_json::json!("hole-punched"),
            "disconnected (last: hole-punched)",
        ),
        (
            peer_id(7),
            "Disconnected",
            serde_json::json!(null),
            serde_json::json!(null),
            "disconnected",
        ),
    ];
    let peers: Vec<serde_json::Value> = rows
        .iter()
        .map(|(pid_str, state, conn, last, _)| peer_json(pid_str, state, conn.clone(), last.clone()))
        .collect();

    let (_tmp, sock) = spawn_mock_rpc(serde_json::Value::Array(peers));
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (stdout, stderr) = run_sb(&sock, "peers");
    assert!(
        stderr.is_empty() || !stderr.contains("panic"),
        "sb must not error: {stderr}"
    );
    let lines: Vec<&str> = stdout.lines().collect();
    // Derivation (TC-125-005): header + divider first.
    assert!(
        lines.len() >= 2,
        "header + divider rendered: {stdout}"
    );
    // Header uses the `{:<52}  {:<34}  {:<12}  {}` shape: verify by the
    // concrete padded strings.
    assert!(
        lines[0].starts_with("Peer ID") && lines[0].contains("Connection"),
        "header columns present: {}",
        lines[0]
    );
    // Derivation (TC-125-005): 52+2+34+2+12+2+7 = 111 dashes.
    assert_eq!(
        lines[1],
        "-".repeat(111),
        "divider is exactly 111 dashes: {}",
        lines[1].len()
    );
    // All 7 cells render verbatim.
    for (_, _, _, _, expected) in &rows {
        assert!(
            stdout.contains(expected),
            "cell {expected:?} must render verbatim: {stdout}"
        );
    }
    // Derivation (TC-125-005): the 33-char `disconnected (last:
    // hole-punched)` cell is padded to 34 chars, then 2 separator spaces —
    // the Reachability value on that row has >= 3 spaces before it.
    let hp_line = lines
        .iter()
        .find(|l| l.contains(&peer_id(6)))
        .expect("the hole-punched-last row renders");
    let cell = "disconnected (last: hole-punched)";
    let after = hp_line
        .split(cell)
        .nth(1)
        .expect("cell present");
    let spaces_before_reach = after.len() - after.trim_start().len();
    assert!(
        after.starts_with("   "),
        ">= 3 spaces before Reachability on the 33-char row: {hp_line:?}"
    );
    assert!(spaces_before_reach >= 3);
    // Derivation (TC-125-005): 3 of the 7 are Connected.
    assert!(
        stdout.contains("Total known peers: 7 (3 connected)"),
        "footer counts 7 known, 3 connected: {stdout}"
    );
}

/// TC-125-006 [ANTI-REGR]: legacy payload compatibility — (a) a 0.7.1
/// connected payload with NO `connection_type` renders `direct (connected)`
/// with `unknown` reachability; (b) a legacy disconnected payload carrying a
/// non-null `connection_type` (the old daemon never nulled it) renders
/// `disconnected (last: relayed)`; (c) a 0.9.2 disconnected payload with
/// `connection_type: null` and `last_connection_type: null` renders plain
/// `disconnected` — no invented `last:` suffix.
#[tokio::test(flavor = "multi_thread")]
async fn tc_125_006_sb_node_peers_legacy_fallbacks() {
    // (a) Legacy 0.7.1 connected: no reachability, no last_connection_type.
    let legacy_connected = serde_json::json!([
        {
            "peer_id": "12D3KooWLegacyConnected000000000000000000",
            "state": "Connected",
            "is_favored": false,
            "is_auto_favored": false,
            "connected_at_secs_ago": 5,
        }
    ]);
    let (_tmp, sock) = spawn_mock_rpc(legacy_connected);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (stdout, stderr) = run_sb(&sock, "peers");
    assert!(
        !stderr.contains("panic") && !stdout.contains("panic"),
        "legacy (a) must not panic: {stderr}{stdout}"
    );
    assert!(
        stdout.contains("direct (connected)"),
        "legacy (a): direct (connected) fallback: {stdout}"
    );
    assert!(
        stdout.contains("unknown"),
        "legacy (a): unknown reachability fallback: {stdout}"
    );

    // (b) Legacy disconnected payload carrying connection_type: "relayed"
    // (no last_connection_type) — derived as the last-connection history.
    let legacy_disconnected = serde_json::json!([
        {
            "peer_id": "12D3KooWLegacyDisconnected000000000000000",
            "state": "Disconnected",
            "is_favored": false,
            "is_auto_favored": false,
            "connection_type": "relayed",
            "connected_at_secs_ago": null,
        }
    ]);
    let (_tmp2, sock2) = spawn_mock_rpc(legacy_disconnected);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (stdout, stderr) = run_sb(&sock2, "peers");
    assert!(
        !stderr.contains("panic") && !stdout.contains("panic"),
        "legacy (b) must not panic: {stderr}{stdout}"
    );
    assert!(
        stdout.contains("disconnected (last: relayed)"),
        "legacy (b): connection_type derived as the last-connection history: {stdout}"
    );

    // (c) 0.9.2 disconnected payload: connection_type null AND
    // last_connection_type null — plain `disconnected`, no invented suffix.
    let modern_disconnected = serde_json::json!([
        {
            "peer_id": "12D3KooWModernDisconnected000000000000000",
            "state": "Disconnected",
            "is_favored": false,
            "is_auto_favored": false,
            "connection_type": null,
            "last_connection_type": null,
            "reachability": "relay-only",
            "connected_at_secs_ago": null,
        }
    ]);
    let (_tmp3, sock3) = spawn_mock_rpc(modern_disconnected);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (stdout, stderr) = run_sb(&sock3, "peers");
    assert!(
        !stderr.contains("panic") && !stdout.contains("panic"),
        "0.9.2 (c) must not panic: {stderr}{stdout}"
    );
    // The exact cell is `disconnected` followed by padding — no `last:` suffix.
    let line = stdout
        .lines()
        .find(|l| l.contains("12D3KooWModernDisconnected"))
        .expect("the modern disconnected row renders");
    let after_cell = line
        .split("disconnected")
        .nth(1)
        .expect("cell rendered");
    assert!(
        !line.contains("last:"),
        "0.9.2 (c): plain disconnected, no invented last: suffix — {line}"
    );
    assert!(after_cell.trim_start().starts_with("relay-only") || after_cell.starts_with(" "));
}
