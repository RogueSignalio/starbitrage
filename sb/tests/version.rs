// TC-96-100: binary-level regression test for `sb --version`.
//
// The root workspace previously had no `default-members`, so a plain
// `cargo build --release` only built the root package bins and left a stale
// CLI binary in target/release/. This test requires the built `sb` binary to
// report the current workspace version, proving that the `default-members`
// fix refreshes it.
//
// Re-baselined for the 0.9.0 Starbitrage rename (#112, SE run #1662 Chunk 1):
// the `tw` crate is now `sb` and `--version` prints "sb <workspace version>".

/// Read the expected version from the workspace root Cargo.toml package table.
fn expected_version() -> String {
    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest_dir.parent().expect("sb crate must be in workspace");
    let content = std::fs::read_to_string(root.join("Cargo.toml"))
        .expect("failed to read workspace Cargo.toml");
    // The root Cargo.toml has the package version as a simple quoted string.
    let version_line = content
        .lines()
        .find(|l| l.trim_start().starts_with("version"))
        .expect("workspace Cargo.toml must have a version line");
    version_line
        .split('=')
        .nth(1)
        .expect("version line must contain '='")
        .trim()
        .trim_matches('"')
        .to_owned()
}

#[test]
fn tc_96_100_tw_binary_reports_workspace_version() {
    let expected = expected_version();
    let sb_bin = env!("CARGO_BIN_EXE_sb");

    let output = std::process::Command::new(sb_bin)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| panic!("failed to run sb --version: {e}"));

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "sb --version failed: stdout={stdout}, stderr={stderr}"
    );

    // Derivation (#112 rename, TC-112-008): the CLI binary is `sb`, so
    // --version prints "sb <workspace version>".
    let expected_line = format!("sb {expected}");
    assert!(
        stdout.contains(&expected_line),
        "sb --version must contain '{expected_line}', got: {stdout}"
    );
}
