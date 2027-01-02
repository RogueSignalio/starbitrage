// TC-89-103/104/105 + TC-96-101/102/105: release version consistency checks.
//
// SE run #1662 Chunk 1 (issue #112): the workspace, crates, binaries, and
// paths carry the Starbitrage names.  SE run #1678 Step 5 Chunk 3 (#120):
// the historical pre-0.9.2 CHANGELOG guards were deleted with the clean
// single-epoch changelog (TC-120-033 guards the new document), and the
// branding audit was rewritten as a strict zero-exclusion scan.
//
// Chunk 1 additions: TC-112-001..009 and TC-107-003 (see each test's
// derivation comments for the spec source of every literal).

use std::path::PathBuf;

fn workspace_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read_file(path: &str) -> String {
    let full = workspace_dir().join(path);
    std::fs::read_to_string(&full).unwrap_or_else(|e| panic!("failed to read {path}: {e}"))
}

/// Derive the expected self-version from the root Cargo.toml package table.
fn expected_version() -> String {
    let content = read_file("Cargo.toml");
    let manifest: toml::Value = content.parse().expect("Cargo.toml must be valid TOML");
    manifest["package"]["version"]
        .as_str()
        .expect("Cargo.toml package.version must be a string")
        .to_owned()
}

/// Ensure the cross-package `sb` binary exists before a test that runs it.
///
/// WHY this exists: `CARGO_BIN_EXE_*` is only set for bins of the package the
/// test target belongs to, so a root-package test cannot reference the `sb`
/// member binary directly.  `cargo test --test release_version` builds only
/// the root package's bins (sbd, sbadmin), so `sb` is built here on demand
/// (once per test-binary process) exactly like tests/common/mod.rs does for
/// the integration suites.
fn ensure_sb_built() {
    use std::sync::OnceLock;
    static GUARD: OnceLock<()> = OnceLock::new();
    GUARD.get_or_init(|| {
        let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
        let mut cmd = std::process::Command::new("cargo");
        cmd.arg("build").arg("-p").arg("sb").arg("--bins");
        if profile == "release" {
            cmd.arg("--release");
        }
        let output = cmd
            .current_dir(workspace_dir())
            .output()
            .unwrap_or_else(|e| panic!("failed to execute cargo build -p sb: {e}"));
        assert!(
            output.status.success(),
            "cargo build -p sb failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    });
}

/// Locate the built `sb` binary (TC-118-004: reliable across Cargo
/// 1.85..1.100+ target-dir layouts).
///
/// Resolution order:
/// 1. The directory of `CARGO_BIN_EXE_sbd` — the authoritative location
///    cargo reports for this test run's sibling root-crate binary.  `sb`
///    is a workspace-member binary but cargo build -p sb places it in the
///    SAME `<target>/<profile>/` directory, so the sbd sibling is the
///    natural anchor.  This honors a custom CARGO_TARGET_DIR without any
///    path walking.
/// 2. Legacy fallback: `<workspace>/target/<profile>/sb` (pre-#118 shape).
///
/// We deliberately do NOT use current_exe(): on newer Cargo layouts the
/// test executable may live deeper than `target/<profile>/deps/`, making
/// ancestor-walking brittle.
fn sb_bin_path() -> PathBuf {
    ensure_sb_built();
    let sbd_path = PathBuf::from(env!("CARGO_BIN_EXE_sbd"));
    let sibling = sbd_path
        .parent()
        .map(|dir| dir.join("sb"))
        .expect("CARGO_BIN_EXE_sbd has a parent");
    if sibling.exists() {
        return sibling;
    }
    // Fallback for unusual layouts: the pre-#118 workspace target path.
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    workspace_dir().join("target").join(profile).join("sb")
}

// TC-89-103 (re-baselined 0.9.0, #112): Cargo.toml and sb/Cargo.toml both
// report the root package version.
#[test]
fn tc_89_103_cargo_toml_version_matches_root() {
    let expected = expected_version();
    // Derivation (#112 rename): the `tw` member crate is now `sb`.
    for path in &["Cargo.toml", "sb/Cargo.toml"] {
        let content = read_file(path);
        let line = content
            .lines()
            .find(|l| l.trim_start().starts_with("version"))
            .unwrap_or_else(|| panic!("no version line found in {path}"));
        assert!(
            line.contains(&expected),
            "{path} version must be {expected}, got: {line}"
        );
    }
}

// TC-89-104 (re-baselined 0.9.0, #112): Cargo.lock is consistent with the
// version bump.
#[test]
fn tc_89_104_cargo_lock_has_no_stale_self_references() {
    let expected = expected_version();
    let content = read_file("Cargo.lock");
    // The lockfile may legitimately reference historical peer software
    // versions, but the self-package entries for starbitrage and sb must
    // match the current workspace version.

    let lock: toml::Value = content.parse().expect("Cargo.lock must be valid TOML");
    let packages = lock
        .get("package")
        .and_then(|p| p.as_array())
        .expect("Cargo.lock must have a package array");
    let mut found_starbitrage = false;
    let mut found_sb = false;
    for pkg in packages {
        let name = pkg.get("name").and_then(|n| n.as_str());
        let version = pkg.get("version").and_then(|v| v.as_str());
        // Derivation (#112 rename): the root crate carries the current name.
        if name == Some("starbitrage") {
            assert_eq!(
                version,
                Some(expected.as_str()),
                "starbitrage self-version in Cargo.lock must be {expected}"
            );
            found_starbitrage = true;
        }
        // Derivation (#112 rename): member crate tw -> sb.
        if name == Some("sb") {
            assert_eq!(
                version,
                Some(expected.as_str()),
                "sb self-version in Cargo.lock must be {expected}"
            );
            found_sb = true;
        }
    }
    assert!(found_starbitrage, "starbitrage package must be present in Cargo.lock");
    assert!(found_sb, "sb package must be present in Cargo.lock");
}

// TC-96-101 (re-baselined 0.9.0, #112): Workspace default-members includes
// the sb crate so a plain `cargo build --release` refreshes target/release/sb.
#[test]
fn tc_96_101_default_members_includes_tw() {
    let content = read_file("Cargo.toml");
    let manifest: toml::Value = content.parse().expect("Cargo.toml must be valid TOML");
    let default_members = manifest["workspace"]["default-members"]
        .as_array()
        .expect("workspace.default-members must be an array");
    let members: Vec<String> = default_members
        .iter()
        .map(|v| {
            v.as_str()
                .expect("workspace.default-members items must be strings")
                .to_owned()
        })
        .collect();
    // Derivation (#112 rename): the `tw` member is now `sb`.
    assert!(
        members.contains(&"sb".to_owned()),
        "workspace.default-members must contain 'sb', got: {members:?}"
    );
    assert!(
        members.contains(&".".to_owned()),
        "workspace.default-members must contain '.', got: {members:?}"
    );
}

// TC-96-110 (re-baselined for the 0.8.0 cutover, SE run #1636): this is now a
// TC-96-105 (re-baselined 0.9.0, #112): Binary-level version checks for sbd
// and sbadmin.
#[test]
fn tc_96_105_sbd_and_sbadmin_binaries_report_workspace_version() {
    let expected = expected_version();

    // Derivation (#112 rename): the daemon bin is `sbd`, the admin bin is
    // `sbadmin`, so CARGO_BIN_EXE_* keys follow those [[bin]] names.
    let sbd_bin = env!("CARGO_BIN_EXE_sbd");
    let sbadmin_bin = env!("CARGO_BIN_EXE_sbadmin");

    for (name, path) in [("sbd", sbd_bin), ("sbadmin", sbadmin_bin)] {
        let output = std::process::Command::new(path)
            .arg("--version")
            .output()
            .unwrap_or_else(|e| panic!("failed to run {name} --version: {e}"));
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "{name} --version failed: stdout={stdout}, stderr={stderr}"
        );
        let expected_prefix = format!("{name} {expected}");
        assert!(
            stdout.contains(&expected_prefix),
            "{name} --version must contain '{expected_prefix}', got: {stdout}"
        );
    }
}

// TC-111-090 (SE run #1636, Chunk 3; re-baselined #112, SE run #1662 Chunk 1;
// re-baselined #120 at v0.9.2): the release bump is explicit — root
// Cargo.toml, sb/Cargo.toml, and both Cargo.lock self-entries must all read
// 0.9.2 (tc_89_103/104 remain the derived guards; this one pins the literal
// so a partial bump cannot slip through).
#[test]
fn tc_111_090_explicit_0_8_0_release_bump() {
    // Derivation (#120): 0.9.2 ships the clean-slate public cutover
    // (Galactic Center domain + public repo URL); every manifest and lock
    // self-entry must agree.
    // RE-BASELINE (#16, SE Run #1692 Chunk 5): 0.9.2 -> 0.10.0 — the
    // Star System Visualizer release (#16): manifest + lock agreement.
    // RE-BASELINE (#29, SE Run #1715 Chunk 4): 0.10.0 -> 0.10.1 — the
    // landing page / mobile observatory / sync-trust patch release.
    let content = read_file("Cargo.toml");
    let manifest: toml::Value = content.parse().expect("Cargo.toml must be valid TOML");
    assert_eq!(
        manifest["package"]["version"].as_str(),
        Some("0.10.1"),
        "root Cargo.toml package.version must be 0.10.1"
    );
    // Derivation (#112 A1): the root package is `starbitrage`.
    assert_eq!(
        manifest["package"]["name"].as_str(),
        Some("starbitrage"),
        "root Cargo.toml package.name must be starbitrage"
    );

    let sb = read_file("sb/Cargo.toml");
    let sb_manifest: toml::Value = sb.parse().expect("sb/Cargo.toml must be valid TOML");
    assert_eq!(
        sb_manifest["package"]["version"].as_str(),
        Some("0.10.1"),
        "sb/Cargo.toml package.version must be 0.10.1"
    );
    assert_eq!(
        sb_manifest["package"]["name"].as_str(),
        Some("sb"),
        "sb/Cargo.toml package.name must be sb"
    );

    let lock = read_file("Cargo.lock");
    // Derivation (#112 rename, #120 bump): lock self-entries follow the
    // renamed packages at the current workspace version (0.10.1,
    // #29 Chunk 4 / SE #1715).
    assert!(
        lock.contains("name = \"starbitrage\"\nversion = \"0.10.1\""),
        "Cargo.lock starbitrage self-entry must be 0.10.1"
    );
    assert!(
        lock.contains("name = \"sb\"\nversion = \"0.10.1\""),
        "Cargo.lock sb self-entry must be 0.10.1"
    );
}

// TC-111-091 (SE run #1636, Chunk 4; re-baselined #112, SE run #1662
// Chunk 1; version pin re-baselined #120 at v0.9.2): process-level
// `--version` checks on all three freshly-built workspace binaries —
// sb, sbd, and sbadmin must all report the current release.
#[test]
fn tc_111_091_all_binaries_report_0_8_0() {
    // Derivation (#112 rename): the three workspace binaries are sb,
    // sbd, and sbadmin; each is pinned to the literal current version so
    // a partial bump or a stale binary cannot slip through the gate.
    let sb_path = sb_bin_path();

    for (name, path) in [
        ("sbd", env!("CARGO_BIN_EXE_sbd").to_string()),
        ("sb", sb_path.to_string_lossy().to_string()),
        ("sbadmin", env!("CARGO_BIN_EXE_sbadmin").to_string()),
    ] {
        let output = std::process::Command::new(&path)
            .arg("--version")
            .output()
            .unwrap_or_else(|e| panic!("failed to run {name} --version: {e}"));
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{name} --version failed: {stdout}"
        );
        // Derivation (#120, re-baselined at v0.9.2; #16 Chunk 5;
        // #29 Chunk 4 / SE #1715: 0.10.1 is the release this run ships —
        // TC-111-090 pins the manifest literal).
        let expected = format!("{name} 0.10.1");
        assert!(
            stdout.contains(&expected),
            "{name} --version must report '{expected}', got: {stdout}"
        );
    }
}

// =============================================================================
// SE run #1662 Chunk 1 (#112): license, workspace packaging, and zero-warning
// structural guards — TC-112-001..009 (minus the shell-gate legs) and
// TC-107-003.
// =============================================================================

// TC-112-001: LICENSE is the canonical PolyForm Noncommercial 1.0.0 text with
// the Rogue Signal required notice on line 1, and zero MIT residue.
#[test]
fn tc_112_001_license_is_polyform_noncommercial_with_required_notice() {
    let raw = read_file("LICENSE");

    // Derivation (A1 + PolyForm ## Notices clause): line 1 must be the exact
    // required notice so redistributors are legally obligated to preserve it.
    let mut lines = raw.lines();
    assert_eq!(
        lines.next(),
        Some("Required Notice: Copyright (c) 2026 Rogue Signal"),
        "LICENSE line 1 must be the exact Required Notice"
    );
    // Derivation (task spec): blank line separating the notice from the body.
    assert_eq!(lines.next(), Some(""), "LICENSE line 2 must be blank");

    // Derivation (TC-112-001): the body contains the canonical license text
    // verbatim.
    assert!(
        raw.contains("# PolyForm Noncommercial License 1.0.0"),
        "LICENSE must contain the canonical PolyForm header"
    );
    assert!(
        raw.contains("https://polyformproject.org/licenses/noncommercial/1.0.0"),
        "LICENSE must contain the canonical PolyForm URL"
    );

    // Derivation (TC-112-001): 0 stray backslash escapes (e.g. no \\( or \\[).
    assert!(
        !raw.contains('\\'),
        "LICENSE must contain no stray backslash escapes"
    );

    // Derivation (TC-112-001): 0 residual MIT license text.
    assert!(
        !raw.contains("MIT License"),
        "LICENSE must not contain any residual 'MIT License' line"
    );
    assert!(
        !raw.contains("Permission is hereby granted, free of charge"),
        "LICENSE must not contain residual MIT grant text"
    );
}

// TC-112-002: CONTRIBUTING.md documents the inbound (MIT OR Apache-2.0 to
// Rogue Signal) and outbound (PolyForm-Noncommercial-1.0.0) license terms.
#[test]
fn tc_112_002_contributing_documents_inbound_and_outbound_licenses() {
    let raw = read_file("CONTRIBUTING.md");

    // Derivation (A1): the file exists and is non-empty.
    assert!(!raw.trim().is_empty(), "CONTRIBUTING.md must be non-empty");

    // Derivation (A1): outbound distribution is governed by
    // PolyForm-Noncommercial-1.0.0 (the LICENSE file).
    assert!(
        raw.contains("PolyForm-Noncommercial-1.0.0"),
        "CONTRIBUTING.md must name the outbound PolyForm-Noncommercial-1.0.0 license"
    );
    assert!(
        raw.contains("[`LICENSE`](LICENSE)"),
        "CONTRIBUTING.md must link the LICENSE file as the outbound license"
    );

    // Derivation (A1): submitting a contribution grants Rogue Signal a
    // perpetual, worldwide, non-exclusive, royalty-free inbound license under
    // MIT OR Apache-2.0.
    assert!(
        raw.contains("Rogue Signal"),
        "CONTRIBUTING.md must name Rogue Signal as the inbound licensee"
    );
    for term in [
        "perpetual",
        "worldwide",
        "non-exclusive",
        "royalty-free",
    ] {
        assert!(
            raw.contains(term),
            "CONTRIBUTING.md inbound grant must contain '{term}'"
        );
    }
    assert!(
        raw.contains("MIT OR Apache-2.0"),
        "CONTRIBUTING.md must grant the inbound license under 'MIT OR Apache-2.0'"
    );

    // Derivation (A1): Rogue Signal's right to distribute under BOTH the
    // noncommercial terms and separate commercial terms is preserved.
    assert!(
        raw.contains("commercial"),
        "CONTRIBUTING.md must preserve Rogue Signal's separate commercial-terms option"
    );
}

// TC-112-003: the workspace manifests fully reflect the rename.
#[test]
fn tc_112_003_workspace_manifests_renamed() {
    let root: toml::Value = read_file("Cargo.toml")
        .parse()
        .expect("Cargo.toml must be valid TOML");
    let sb: toml::Value = read_file("sb/Cargo.toml")
        .parse()
        .expect("sb/Cargo.toml must be valid TOML");

    // --- root manifest ---
    // Derivation (#112 TC-112-003): members == [".", "sb"].
    let members: Vec<String> = root["workspace"]["members"]
        .as_array()
        .expect("workspace.members must be an array")
        .iter()
        .map(|v| v.as_str().expect("members must be strings").to_owned())
        .collect();
    assert_eq!(members, vec![".", "sb"], "workspace.members must be ['.', 'sb']");
    let default_members: Vec<String> = root["workspace"]["default-members"]
        .as_array()
        .expect("workspace.default-members must be an array")
        .iter()
        .map(|v| v.as_str().expect("default-members must be strings").to_owned())
        .collect();
    assert_eq!(
        default_members,
        vec![".", "sb"],
        "workspace.default-members must be ['.', 'sb']"
    );

    // Derivation (A1 packaging seam): workspace.package.license-file == "LICENSE".
    assert_eq!(
        root["workspace"]["package"]["license-file"].as_str(),
        Some("LICENSE"),
        "workspace.package.license-file must be 'LICENSE'"
    );

    // Derivation (#112, re-baselined #120 at 0.9.2; #16 Chunk 5;
    // #29 Chunk 4 / SE #1715 at 0.10.1):
    // package.name == "starbitrage" and the workspace version is 0.10.1.
    assert_eq!(root["package"]["name"].as_str(), Some("starbitrage"));
    assert_eq!(root["package"]["version"].as_str(), Some("0.10.1"));
    // Derivation (A1): license-file is inherited from the workspace, and no
    // bare `license =` key may sit alongside it (TC-112-005 overlap).
    assert_eq!(root["package"]["license-file"].get("workspace"), Some(&toml::Value::Boolean(true)));
    assert!(
        root["package"].get("license").is_none(),
        "root Cargo.toml must not declare license = alongside license-file"
    );

    // Derivation (#112): [[bin]] defines only sbd and sbadmin with the
    // renamed source paths.
    let root_bins: Vec<(String, String)> = root["bin"]
        .as_array()
        .expect("root [[bin]] array")
        .iter()
        .map(|b| {
            (
                b["name"].as_str().expect("bin name").to_owned(),
                b["path"].as_str().expect("bin path").to_owned(),
            )
        })
        .collect();
    assert_eq!(
        root_bins,
        vec![
            ("sbd".to_owned(), "src/bin/sbd.rs".to_owned()),
            ("sbadmin".to_owned(), "src/bin/sbadmin.rs".to_owned()),
        ],
        "root [[bin]] must be exactly sbd + sbadmin"
    );

    // --- sb member manifest ---
    // Derivation (#120, #16 Chunk 5; #29 Chunk 4 / SE #1715): the sb
    // member follows the 0.10.1 bump.
    assert_eq!(sb["package"]["name"].as_str(), Some("sb"));
    assert_eq!(sb["package"]["version"].as_str(), Some("0.10.1"));
    assert_eq!(sb["package"]["license-file"].get("workspace"), Some(&toml::Value::Boolean(true)));
    assert!(
        sb["package"].get("license").is_none(),
        "sb/Cargo.toml must not declare license = alongside license-file"
    );
    // Derivation (#112): [[bin]] name = "sb", path = "src/main.rs".
    assert_eq!(
        sb["bin"][0]["name"].as_str(),
        Some("sb"),
        "sb [[bin]] name must be sb"
    );
    assert_eq!(
        sb["bin"][0]["path"].as_str(),
        Some("src/main.rs"),
        "sb [[bin]] path must be src/main.rs"
    );
    // Derivation (#112): the member depends on the renamed root crate by path.
    assert_eq!(
        sb["dependencies"]["starbitrage"]["path"].as_str(),
        Some(".."),
        "sb must depend on starbitrage via path = '..'"
    );

    // Derivation (#112 TC-112-003): legacy tw/Cargo.toml does not exist.
    assert!(
        !workspace_dir().join("tw/Cargo.toml").exists(),
        "legacy tw/Cargo.toml must not exist"
    );
}

// TC-112-004: `cargo package --list` succeeds for both crates, includes
// LICENSE, and emits zero license-related warnings.
#[test]
fn tc_112_004_cargo_package_list_includes_license_without_warnings() {
    for pkg in ["starbitrage", "sb"] {
        let output = std::process::Command::new("cargo")
            .args(["package", "-p", pkg, "--list", "--allow-dirty"])
            .current_dir(workspace_dir())
            .output()
            .unwrap_or_else(|e| panic!("failed to run cargo package -p {pkg}: {e}"));
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);

        // Derivation (TC-112-004): both commands exit 0.
        assert!(
            output.status.success(),
            "cargo package -p {pkg} --list failed: stdout={stdout}, stderr={stderr}"
        );
        // Derivation (TC-112-004): the resolved workspace-inherited LICENSE
        // appears in both listings (workspace inheritance resolves it into
        // the sb member package too).
        assert!(
            stdout.lines().any(|l| l.trim() == "LICENSE"),
            "cargo package -p {pkg} --list must include LICENSE, got: {stdout}"
        );
        // Derivation (TC-112-004): stderr has 0 `warning:` lines about
        // license / license-file (e.g. the conflicting-keys warning).
        let license_warnings = stderr
            .lines()
            .filter(|l| l.contains("warning:") && (l.contains("license") || l.contains("license-file")))
            .count();
        assert_eq!(
            license_warnings, 0,
            "cargo package -p {pkg} must emit no license warnings, stderr: {stderr}"
        );
    }
}

// TC-112-005: no conflicting `license` SPDX keys; the member crate inherits
// license-file from the workspace rather than a bare relative string.
#[test]
fn tc_112_005_no_conflicting_license_keys() {
    let root: toml::Value = read_file("Cargo.toml")
        .parse()
        .expect("Cargo.toml must be valid TOML");
    let sb: toml::Value = read_file("sb/Cargo.toml")
        .parse()
        .expect("sb/Cargo.toml must be valid TOML");

    // Derivation (TC-112-005): neither manifest declares `license =` —
    // cargo warns when both are present and TC-112-003 forbids it.
    assert!(root["package"].get("license").is_none());
    assert!(sb["package"].get("license").is_none());

    // Derivation (Step 2 packaging seam): sb/Cargo.toml must use
    // license-file.workspace = true; a bare string "LICENSE" resolves
    // relative to sb/ and breaks `cargo package -p sb` on cargo 1.95+.
    let sb_lf = &sb["package"]["license-file"];
    assert_eq!(
        sb_lf.get("workspace"),
        Some(&toml::Value::Boolean(true)),
        "sb/Cargo.toml license-file must be {{ workspace = true }}, got: {sb_lf:?}"
    );
    assert!(
        sb_lf.as_str().is_none(),
        "sb/Cargo.toml license-file must not be a bare string"
    );
}

// TC-112-006: Cargo.lock carries the current self-entries and no
// pre-rebrand crate names.
#[test]
fn tc_112_006_cargo_lock_renamed_self_entries() {
    let lock: toml::Value = read_file("Cargo.lock")
        .parse()
        .expect("Cargo.lock must be valid TOML");
    let packages = lock
        .get("package")
        .and_then(|p| p.as_array())
        .expect("Cargo.lock must have a package array");

    let mut names: Vec<&str> = Vec::new();
    for pkg in packages {
        names.push(pkg.get("name").and_then(|n| n.as_str()).expect("package name"));
    }
    // Derivation (#112 rename, #120 bump; #16 Chunk 5; #29 Chunk 4 /
    // SE #1715): starbitrage and sb are present at 0.10.1.
    for (name, version) in [("starbitrage", "0.10.1"), ("sb", "0.10.1")] {
        let entry = packages
            .iter()
            .find(|p| p.get("name").and_then(|n| n.as_str()) == Some(name))
            .unwrap_or_else(|| panic!("Cargo.lock must contain package {name}"));
        assert_eq!(
            entry.get("version").and_then(|v| v.as_str()),
            Some(version),
            "Cargo.lock {name} self-entry must be {version}"
        );
    }
    // Derivation (#112 TC-112-006, #120 3A): zero pre-rebrand crate names.
    // WHY concat!(): the legacy names are assembled at runtime so this
    // file passes its own zero-exclusion branding audit (tc_112_011).
    let legacy_root = concat!("trade", "wars");
    let legacy_cli = concat!("t", "w");
    assert!(
        !names.contains(&legacy_root),
        "Cargo.lock must contain no pre-rebrand root-crate entry"
    );
    assert!(
        !names.contains(&legacy_cli),
        "Cargo.lock must contain no pre-rebrand CLI-crate entry"
    );
}

// TC-112-007: the orphan pre-Phase-4 root autobin is gone and the workspace
// exposes exactly 3 bin targets: sb, sbd, sbadmin.
#[test]
fn tc_112_007_exactly_three_bin_targets() {
    // Derivation (#112 TC-112-007): src/main.rs must not exist (the obsolete
    // root autobin would surface as a 4th `starbitrage` bin target).
    assert!(
        !workspace_dir().join("src/main.rs").exists(),
        "orphan src/main.rs must not exist"
    );

    let output = std::process::Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(workspace_dir())
        .output()
        .unwrap_or_else(|e| panic!("failed to run cargo metadata: {e}"));
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let meta: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("cargo metadata emits valid JSON");

    let mut bins: Vec<String> = Vec::new();
    for pkg in meta["packages"].as_array().expect("packages array") {
        for target in pkg["targets"].as_array().expect("targets array") {
            if target["kind"]
                .as_array()
                .expect("kind array")
                .iter()
                .any(|k| k == "bin")
            {
                bins.push(target["name"].as_str().expect("bin name").to_owned());
            }
        }
    }
    // Derivation (#112 TC-112-007): exactly 3 bin targets — sb, sbd, sbadmin
    // (zero starbitrage autobin, zero pre-rebrand short names).
    let mut sorted = bins.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        vec!["sb".to_owned(), "sbadmin".to_owned(), "sbd".to_owned()],
        "workspace must expose exactly the sb, sbd, sbadmin bin targets, got: {bins:?}"
    );
}

// TC-112-008 (completed in SE run #1662 Chunk 3 with the CLI help/banner
// rebrand): --version reports the renamed identity at 0.9.0 on all three
// binaries, --help exits 0, and each --help references Starbitrage /
// ~/.starbitrage / sbd.sock while containing ZERO case-insensitive matches
// for the banned pre-rebrand names.
#[test]
fn tc_112_008_binaries_report_renamed_version() {
    let sb_path = sb_bin_path();

    for (name, path) in [
        ("sb", sb_path.to_string_lossy().to_string()),
        ("sbd", env!("CARGO_BIN_EXE_sbd").to_string()),
        ("sbadmin", env!("CARGO_BIN_EXE_sbadmin").to_string()),
    ] {
        // --version must succeed.
        let out = std::process::Command::new(&path)
            .arg("--version")
            .output()
            .unwrap_or_else(|e| panic!("failed to run {name} --version: {e}"));
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success(),
            "{name} --version failed: {stdout}"
        );
        // Derivation (#112 TC-112-008, re-baselined #120 for 0.9.2;
        // #16 Chunk 5; #29 Chunk 4 / SE #1715): --version outputs match
        // "sb 0.10.1" etc.
        let expected = format!("{name} 0.10.1");
        assert!(
            stdout.contains(&expected),
            "{name} --version must report '{expected}', got: {stdout}"
        );

        // --help must exit 0 (clap usage renders with the renamed binary).
        let help = std::process::Command::new(&path)
            .arg("--help")
            .output()
            .unwrap_or_else(|e| panic!("failed to run {name} --help: {e}"));
        assert!(
            help.status.success(),
            "{name} --help failed: {}",
            String::from_utf8_lossy(&help.stdout)
        );
        // Derivation (#112 TC-112-008): usage line is driven by the renamed
        // clap `name` attribute.
        let help_text = String::from_utf8_lossy(&help.stdout);
        assert!(
            help_text.contains(&format!("Usage: {name}")),
            "{name} --help must print 'Usage: {name}', got: {help_text}"
        );

        // Derivation (#112 TC-112-008): --help references the Starbitrage
        // identity and the ~/.starbitrage default paths.
        assert!(
            help_text.contains("Starbitrage"),
            "{name} --help must reference Starbitrage, got: {help_text}"
        );
        assert!(
            help_text.contains("~/.starbitrage"),
            "{name} --help must reference the ~/.starbitrage defaults, got: {help_text}"
        );
        // Derivation (#112 TC-112-008): the CLIs that take a --socket
        // option (sb, sbadmin) name their ~/.starbitrage/sbd.sock default.
        // sbd has no --socket flag (it serves the socket), so the sbd.sock
        // reference applies to the client binaries only.
        if name == "sb" || name == "sbadmin" {
            assert!(
                help_text.contains("sbd.sock"),
                "{name} --help must reference sbd.sock, got: {help_text}"
            );
        }
        // Derivation (#112 TC-112-008, #120 3A): 0 case-insensitive matches
        // for the pre-rebrand names in any --help output.  The needle list
        // is assembled at runtime so this file passes its own audit.
        let lower = help_text.to_lowercase();
        let legacy_names = [
            concat!("trade", "wars"),
            concat!("tw", "d"),
            concat!("tw", "admin"),
        ];
        for legacy in legacy_names {
            assert!(
                !lower.contains(legacy),
                "{name} --help must contain zero '{legacy}' matches, got: {help_text}"
            );
        }
    }
}

// =============================================================================
// SE run #1670 Step 5 Chunk 1 (#123): TC-123-005 (Cargo.toml tempfile dedup)
// and TC-123-006 (zero cross-package assert_cmd cargo-bin sites in tests/).
// =============================================================================

// TC-123-005 (#123): `tempfile` must live ONLY under [dependencies].
//
// Derivation (TC-123-005): production code calls tempfile::NamedTempFile::new_in
// at src/daemon/migration.rs:99 and :257 and src/daemon/bandwidth.rs:1093
// (atomic config / capacity.json persistence), so `[dependencies].tempfile`
// must stay exactly `"3"`; the former `[dev-dependencies].tempfile` duplicate
// was pure redundancy because [dependencies] are linked into every test
// target of this crate anyway (tests/release_version.rs, tests/test_cases.rs,
// tests/seam_e2e.rs, ... all see the production crate graph).
#[test]
fn tc_123_005_tempfile_only_in_production_dependencies() {
    let manifest: toml::Value = read_file("Cargo.toml")
        .parse()
        .expect("Cargo.toml must be valid TOML");
    let table = manifest
        .as_table()
        .expect("Cargo.toml must be a top-level table");

    // [dependencies].tempfile must remain exactly "3" (production usage).
    let prod_tempfile = table
        .get("dependencies")
        .and_then(|t| t.as_table())
        .and_then(|t| t.get("tempfile"))
        .and_then(|v| v.as_str());
    assert_eq!(
        prod_tempfile,
        Some("3"),
        "[dependencies].tempfile must stay exactly \"3\" (production tempfile usage)"
    );

    // Derivation (TC-123-005): the expected [dev-dependencies].tempfile
    // value is None — zero entries — after the #123 dedup.
    let dev_tempfile = table
        .get("dev-dependencies")
        .and_then(|t| t.as_table())
        .and_then(|t| t.get("tempfile"));
    assert!(
        dev_tempfile.is_none(),
        "[dev-dependencies] must NOT carry a tempfile entry (duplicate of [dependencies])"
    );

    // The [dependencies] entry is genuinely exercised by production code,
    // not vestigial: verify the actual call sites exist in the sources.
    for src in ["src/daemon/migration.rs", "src/daemon/bandwidth.rs"] {
        let content = read_file(src);
        assert!(
            content.contains("tempfile::"),
            "{src} must still call into the tempfile crate (justifies [dependencies].tempfile)"
        );
    }
}

// TC-123-006 (#123): zero cross-package assert_cmd cargo-bin sites for the
// member binary anywhere under tests/.
//
// Derivation (TC-123-006): the expected count of matches is exactly 0 —
// every `sb` spawn in the root-package integration suites now resolves via
// common::sb_bin_path() (or the baked CARGO_BIN_EXE_sbd path), eliminating
// the assert_cmd legacy-fallback deps/-depth layout assumption (the #123
// panic source under Cargo 1.100+).
#[test]
fn tc_123_006_zero_cross_package_cargo_bin_sb_in_tests() {
    // WHY runtime concat of the needles: this test's own source (and its
    // comments) must never contain the literal needles, or it would flag
    // itself as an offender.
    let needle_sb = ["cargo_", "bin(", "\"sb\"", ")"].concat();
    let needle_ext = ["Command", "CargoExt"].concat();

    let tests_dir = workspace_dir().join("tests");
    let mut offenders: Vec<String> = Vec::new();
    // WHY a recursive walk: the QA scope is the workspace-root integration
    // test files (tests/*.rs), but scanning the whole tests/ tree (e.g.
    // tests/common/mod.rs and any future subdirectory) keeps the audit
    // honest as the suite grows.
    let mut stack = vec![tests_dir];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", dir.display()))
        {
            let entry = entry.expect("valid dir entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let content = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
            for (i, line) in content.lines().enumerate() {
                if line.contains(&needle_sb) || line.contains(&needle_ext) {
                    offenders.push(format!("{}:{}", path.display(), i + 1));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "cross-package assert_cmd cargo-bin sites must not appear in tests/ (TC-123-006): {offenders:?}"
    );
}

// =============================================================================
// SE run #1670 Chunk 4, re-baselined #120: TC-124-001/002 (clean --help).
// =============================================================================

/// TC-124-001 [SEAM][ANTI-REGR] (#124 / Issue #124 Expected; flipped by
/// #120 3A / TC-120-013(a)): `sbd --help` documents
/// `--master-secret` / `STARBITRAGE_MASTER_SECRET` in clean operator
/// prose and carries ZERO mentions of the deleted legacy master-secret
/// fallback — zero internal developer notes (`run()`, `arg parsing`,
/// `see the identity block`, `resolved AFTER`), and zero banned
/// pre-rebrand-name substrings.
#[test]
fn tc_124_001_sbd_help_master_secret_clean() {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_sbd"))
        .arg("--help")
        .output()
        .unwrap_or_else(|e| panic!("failed to run sbd --help: {e}"));
    assert!(output.status.success());
    let help_text = String::from_utf8_lossy(&output.stdout).to_string();
    // Derivation (TC-120-013(a)): the PRIMARY variable is documented in
    // clean operator prose.
    assert!(
        help_text.contains("STARBITRAGE_MASTER_SECRET"),
        "sbd --help must document STARBITRAGE_MASTER_SECRET: {help_text}"
    );
    // Derivation (#120 3A): the legacy fallback spelling is GONE from the
    // help surface (the runtime fallback was deleted).  The needle is
    // concat!-assembled so this audit file's own source carries no
    // banned literal.
    let legacy_needle = concat!("TW_", "MASTER_SECRET");
    assert!(
        !help_text.contains(legacy_needle),
        "sbd --help must contain zero {legacy_needle} mentions: {help_text}"
    );
    // ...in clean operator prose: zero internal developer notes.
    for banned in [
        "run()",
        "arg parsing",
        "see the identity block",
        "resolved AFTER",
    ] {
        assert!(
            !help_text.contains(banned),
            "sbd --help must not contain {banned:?}: {help_text}"
        );
    }
    // TC-112-008 compatibility: zero banned pre-rebrand-name substrings
    // (needle list assembled at runtime for audit-clean source).
    let lower = help_text.to_lowercase();
    let legacy_names = [
        concat!("trade", "wars"),
        concat!("tw", "d"),
        concat!("tw", "admin"),
    ];
    for legacy in legacy_names {
        assert!(
            !lower.contains(legacy),
            "sbd --help must contain zero {legacy:?} matches: {help_text}"
        );
    }
}

/// TC-124-002 [ADV] (#124): every CLI help surface — `sbd`, `sbadmin`,
/// `sbadmin network`, `sb`, `sb init`, `sb node`, `sb system` — carries
/// ZERO leaked internal developer notes (`run()`, `arg parsing`,
/// `NOTE (#`, `TODO`, `FIXME`), and the top-level `sb --help` carries zero
/// pre-rebrand passphrase-variable tokens.
#[test]
fn tc_124_002_all_help_surfaces_no_dev_notes() {
    ensure_sb_built();
    let sb_path = sb_bin_path();
    // (subcommand, argv) pairs for every help surface.
    let surfaces: Vec<(&str, Vec<String>)> = vec![
        ("sbd", vec![]),
        ("sbadmin", vec![]),
        ("sbadmin", vec!["network".into()]),
        ("sb", vec![]),
        ("sb", vec!["init".into()]),
        ("sb", vec!["node".into()]),
        ("sb", vec!["system".into()]),
    ];
    for (bin, argv) in &surfaces {
        let mut cmd = std::process::Command::new(match *bin {
            "sbd" => env!("CARGO_BIN_EXE_sbd"),
            "sbadmin" => env!("CARGO_BIN_EXE_sbadmin"),
            _ => "",
        });
        if *bin == "sb" {
            cmd = std::process::Command::new(&sb_path);
        }
        for arg in argv {
            cmd.arg(arg);
        }
        let output = cmd
            .arg("--help")
            .output()
            .unwrap_or_else(|e| panic!("failed to run {bin} --help: {e}"));
        assert!(
            output.status.success(),
            "{bin} --help must exit 0: {bin:?}"
        );
        let help_text = String::from_utf8_lossy(&output.stdout).to_string();
        // Derivation (TC-124-002): zero internal developer notes on every
        // surface.
        for banned in ["run()", "arg parsing", "NOTE (#", "TODO", "FIXME"] {
            assert!(
                !help_text.contains(banned),
                "{bin} --help must not contain {banned:?}: {help_text}"
            );
        }
        // Derivation (TC-124-002, #120 3A): the TOP-LEVEL sb --help carries
        // zero legacy passphrase-variable tokens (concat!-assembled needle
        // so this audit file's own source carries no banned literal).
        if *bin == "sb" && argv.is_empty() {
            let legacy_prefix = concat!("TRADE", "WARS_");
            assert!(
                !help_text.contains(legacy_prefix),
                "top-level sb --help must contain zero {legacy_prefix}* tokens: {help_text}"
            );
        }
    }
}

// =============================================================================
// SE run #1678 Step 5 Chunk 3 (#120 2A/3A): TC-120-033 (clean single-epoch
// changelog), TC-120-032 (.gitignore hygiene), TC-112-011 (strict
// zero-exclusion AC2 branding audit), TC-120-031 (matcher kill-checks).
// =============================================================================

// TC-120-033 (#120 2A, [ANTI-REGR][BVA]): CHANGELOG.md is a clean
// epoch-per-release document — zero historical pre-0.9.2 sections, and
// the full shipped surface documented per epoch (binaries, wire suite,
// Galactic Center, keystore + CSPRNG provisioning, licensing).
#[test]
fn tc_120_033_changelog_single_epoch_0_9_2() {
    let changelog = read_file("CHANGELOG.md");
    // RE-BASELINE (#16, SE Run #1692 Chunk 5): the changelog opens with the
    // [0.10.0] header (2026-12-26 ship date) directly above the preserved
    // [0.9.2] epoch header (2026-12-23) — a two-epoch public history.
    // RE-BASELINE (#29, SE Run #1715 Chunk 4): the changelog opens with the
    // [0.10.1] header (2027-01-02 ship date) above the preserved [0.10.0]
    // and [0.9.2] epoch headers — an exact three-epoch public history.
    assert!(
        changelog.starts_with("# CHANGELOG\n\n## [0.10.1] — 2027-01-02\n"),
        "CHANGELOG.md must open with the [0.10.1] epoch header, got: {:?}",
        changelog.lines().take(3).collect::<Vec<_>>()
    );
    assert!(
        changelog.contains("## [0.10.0] — 2026-12-26"),
        "the [0.10.0] epoch header must be preserved directly below"
    );
    assert!(
        changelog.contains("## [0.9.2] — 2026-12-23"),
        "the [0.9.2] epoch header must be preserved directly below"
    );
    assert!(
        changelog.contains("Initial Public Release"),
        "the [0.9.2] epoch must be the Initial Public Release"
    );
    // RE-BASELINE (#29 Chunk 4 / SE #1715): EXACTLY THREE release headers —
    // [0.10.1] above [0.10.0] above [0.9.2], zero pre-0.9.2 history.
    let release_headers: Vec<&str> = changelog
        .lines()
        .filter(|l| l.starts_with("## ["))
        .collect();
    assert_eq!(
        release_headers,
        vec![
            "## [0.10.1] — 2027-01-02",
            "## [0.10.0] — 2026-12-26",
            "## [0.9.2] — 2026-12-23",
        ],
        "CHANGELOG.md must carry exactly the [0.10.1] + [0.10.0] + [0.9.2] headers: {release_headers:?}"
    );
    // The [0.10.1] epoch documents the #29/#30/#31/#32/#33 surface —
    // scoped strictly to the section above the [0.10.0] header.
    let v0101 = changelog.split("## [0.10.0]").next().unwrap_or_default();
    for needle in [
        "#29",
        "#30",
        "#31",
        "#32",
        "#33",
        "/galaxy",
        "v8",
    ] {
        assert!(
            v0101.contains(needle),
            "the [0.10.1] epoch must document {needle}"
        );
    }
    // The [0.10.0] epoch documents the #16 visualizer surface — scoped
    // strictly between the [0.10.0] and [0.9.2] headers.
    let v0100 = changelog
        .split("## [0.10.0]")
        .nth(1)
        .unwrap_or_default()
        .split("## [0.9.2]")
        .next()
        .unwrap_or_default();
    for needle in [
        "Star System Visualizer",
        "`[web]`",
        "`--web`",
        "`1.1.0`",
        "`discovered_systems`",
        "`v7`",
        "issue #16",
    ] {
        assert!(
            v0100.contains(needle),
            "the [0.10.0] epoch must document {needle}"
        );
    }
    // Derivation (TC-120-033): the epoch documents the shipped surface.
    for needle in [
        "`sbd`",
        "`sb`",
        "`sbadmin`",
        "wire protocol `1.0.0`",
        "versionless `/starbitrage/*`",
        "`starbitrage.roguesignal.io:4001`",
        "`12D3KooWMP9JJjmr3ibHVKVtekpdCqD7xtk7JtsoPJuViTzJ6u5V`",
        "Argon2id",
        "XChaCha20-Poly1305",
        "fail-closed OS CSPRNG",
        "PolyForm-Noncommercial-1.0.0",
        "MIT OR Apache-2.0",
    ] {
        assert!(
            changelog.contains(needle),
            "the [0.9.2] epoch must document {needle}"
        );
    }
}

// TC-120-032 (#120 3A, [ANTI-REGR]): .gitignore hygiene — zero pre-rebrand
// database ignore entries (they died with the legacy migration), and the
// required ignores (runtime DB, research notes, operator seed DB, the
// private QA specs) all remain present.
#[test]
fn tc_120_032_gitignore_hygiene() {
    let gitignore = read_file(".gitignore");
    // Derivation (TC-120-032): no pre-rebrand db entries.  WHY concat!():
    // the needle is assembled at runtime so this file passes its own
    // zero-exclusion branding audit.
    let legacy_db = concat!("trade", "wars.db");
    assert!(
        !gitignore.contains(legacy_db),
        ".gitignore must carry no pre-rebrand database entries"
    );
    let trimmed: Vec<&str> = gitignore.lines().map(|l| l.trim()).collect();
    // WHY the operator-seed ignore entry is concat!-assembled: TC-REPO-005
    // (tc-repo-049.sh) greps every *.rs for hardcoded references to the
    // operator seed database; a raw literal here would trip that repo
    // hygiene guard in both the private and the exported repository.
    let seed_db_ignore = concat!("galactic-center-", "seed.db");
    for needed in [
        "starbitrage.db",
        "starbitrage.db-journal",
        "/research",
        seed_db_ignore,
        "tests/TEST-CASES-*",
    ] {
        assert!(
            trimmed.contains(&needed),
            ".gitignore must retain the {needed} ignore entry"
        );
    }
}

/// AC2 delimited-token matcher (#120 2A, driven by TC-120-031): true when
/// `token` appears in `content` as a whole token — bounded by
/// non-alphanumeric characters (or the string edges).  Substring
/// occurrences inside base64 blobs or camelCase identifiers do NOT count
/// (a random blob may legally contain the letter run without branding
/// intent).
fn token_matches(content: &str, token: &str) -> bool {
    content
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .any(|word| word.eq_ignore_ascii_case(token))
}

// TC-112-011 (#120 2A/3A re-baseline, [ANTI-REGR][ADV]): strict
// ZERO-exclusion branding audit — EVERY tracked file (git ls-files) is
// scanned case-insensitively for the banned brand/domain/org needles,
// with NO exemptions and NO self-exclusion: this file passes its own
// audit because every needle is assembled at runtime via concat!() from
// brand-free fragments.
//
// WHY tests/TEST-CASES-* is skipped HERE ONLY (#120 1A): the private
// repository carries the internal QA specs; the exported single-commit
// repository does not contain those files at all, so the public repo's
// audit runs with zero exclusions.
#[test]
fn tc_112_011_ac2_zero_legacy_branding() {
    // Enumerate tracked files the same way the QA shell gate does
    // (requires a real git repository with tracked files).
    let output = std::process::Command::new("git")
        .args(["ls-files"])
        .current_dir(workspace_dir())
        .output()
        .expect("run git ls-files");
    assert!(output.status.success(), "git ls-files failed");
    let tracked = String::from_utf8_lossy(&output.stdout);

    // Banned needles, all lowercase, assembled at runtime:
    //   N1: the pre-rebrand project name.
    //   N2: the pre-rebrand admin binary name.
    //   N3: the pre-rebrand master-secret env spelling.
    //   N4: the pre-rebrand env-var prefix form.
    //   N5: the retired bootstrap hostname.
    //   N6: the private development organisation.
    let needles: [&str; 6] = [
        concat!("trade", "wars"),
        concat!("tw", "admin"),
        concat!("tw_", "master_secret"),
        concat!("trade", "wars_"),
        concat!("services.", "renaissancemachine.ai"),
        concat!("nova-", "openclaw"),
    ];

    for path in tracked.lines() {
        // Private-repo-only exclusion (absent from the export).
        if path.starts_with("tests/TEST-CASES-") {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(workspace_dir().join(path)) else {
            continue; // binary blobs (none expected) never brand.
        };
        let lower = content.to_lowercase();
        for needle in needles {
            assert!(
                !lower.contains(needle),
                "AC2: {path} contains banned brand token {needle:?}"
            );
        }
        // The pre-rebrand daemon short name is matched as a DELIMITED TOKEN
        // (not a substring): base64/camelCase letter runs are benign
        // (TC-120-031 drives both shapes).
        let short_name = concat!("tw", "d");
        assert!(
            !token_matches(&content, short_name),
            "AC2: {path} contains the banned daemon-name token"
        );
    }
}

// TC-120-031 (#120 2A, [ADV][BVA]): kill-checks for the AC2 needle set and
// the delimited-token matcher — driven directly against adversarial
// positive injections (assembled at runtime so this file's own source
// stays audit-clean) and benign negative controls.
#[test]
fn tc_120_031_token_matcher_kill_checks() {
    // The banned daemon-name token, runtime-assembled.
    let tok = concat!("tw", "d");

    // Positive attacks: every shape a real legacy reference could take.
    let positives = [
        concat!("tw", "d"),             // bare token
        concat!("TW", "D"),             // case variant
        concat!("tw", "d.rs"),          // source-file path
        concat!("/run/tw", "d.pid"),    // pid path
        concat!("`tw", "d`"),           // backticked prose
        concat!("tw", "d's"),           // possessive prose
        concat!("tw", "d::fn"),         // namespaced path
        concat!("let tw", "d = 1"),     // code local
    ];
    for attack in positives {
        assert!(
            token_matches(attack, tok),
            "K1b: the matcher must catch the delimited token in: {attack:?}"
        );
    }

    // Benign negatives: embedded letter runs do NOT count.
    let negatives = [
        concat!("AbCtw", "dXyZ9"), // base64-style blob (no delimiters)
        concat!("Tw", "dTestEnv"), // camelCase identifier (no delimiters)
        "starbitrage",             // the current brand
        "sbd",                     // the current daemon name
    ];
    for benign in negatives {
        assert!(
            !token_matches(benign, tok),
            "K1b: the matcher must not false-positive on: {benign:?}"
        );
    }

    // Substring needles: the brand family catches every real occurrence
    // shape (probes assembled at runtime, audit-clean source).
    let substring_probes: [(&str, &str); 4] = [
        (concat!("trade", "wars"), concat!("Welcome to Trade", "Wars!")),
        (concat!("tw", "admin"), concat!("run tw", "admin --help")),
        (concat!("tw_", "master_secret"), concat!("export TW_", "MASTER_SECRET=aa")),
        (concat!("trade", "wars_"), concat!("set TRADE", "WARS_DATA_DIR=/tmp")),
    ];
    for (needle, probe) in substring_probes {
        assert!(
            probe.to_lowercase().contains(needle),
            "K1b: the substring needle must catch the real occurrence shape: {probe:?}"
        );
    }
    // The current brand never trips any needle.
    for needle in [
        concat!("trade", "wars"),
        concat!("tw", "admin"),
        concat!("tw_", "master_secret"),
        concat!("trade", "wars_"),
    ] {
        assert!(
            !"starbitrage".contains(needle),
            "K1b: the current brand must never match a banned needle"
        );
    }
}

// TC-112-009: the 9 self-inspecting structural guards now read sbd.rs and// TC-112-009: the 9 self-inspecting structural guards now read sbd.rs and
// the behaviour types are renamed with zero residual legacy references.
#[test]
fn tc_112_009_sbd_self_inspection_source_renamed() {
    let src = read_file("src/bin/sbd.rs");

    // Derivation (#112 TC-112-009, #120 3A): zero residual includes of the
    // pre-rename daemon source file.  WHY concat!(): the needle is
    // assembled at runtime so this file passes its own zero-exclusion
    // branding audit (the token matcher treats the short name as a
    // delimited word).
    let legacy_include = concat!("include_str!(\"", "tw", "d.rs\")");
    assert_eq!(
        src.matches(legacy_include).count(),
        0,
        "sbd.rs must contain no pre-rename daemon-source include sites"
    );
    // Derivation (#112 TC-112-009): all 9 structural guards read sbd.rs.
    assert_eq!(
        src.matches("include_str!(\"sbd.rs\")").count(),
        9,
        "sbd.rs must contain exactly 9 include_str!(\"sbd.rs\") sites"
    );
    // Derivation (#112 rename): the behaviour event type is SbBehaviourEvent.
    assert!(
        src.contains("SbBehaviourEvent"),
        "sbd.rs must use the renamed SbBehaviourEvent"
    );
    assert_eq!(
        src.matches("TwBehaviour").count() + src.matches("TwSwarm").count(),
        0,
        "sbd.rs must contain no residual TwBehaviour/TwSwarm references"
    );
}

// TC-107-003: the #107 unreachable_code allows are method/module-scoped in
// keepalive.rs and transport.rs, never file-wide.
#[test]
fn tc_107_003_unreachable_code_allows_are_scoped() {
    let keepalive = read_file("src/daemon/keepalive.rs");
    let transport = read_file("src/daemon/transport.rs");

    // Derivation (TC-107-003): neither file uses a file-wide inner
    // attribute.  (Checked per-LINE at attribute position so prose comments
    // describing the rule can never satisfy or trip this guard.)
    let has_file_wide_allow = |src: &str| {
        src.lines()
            .any(|l| l.trim_start().starts_with("#![allow(unreachable_code)]"))
    };
    assert!(
        !has_file_wide_allow(&keepalive),
        "keepalive.rs must not use a file-wide inner unreachable_code allow"
    );
    assert!(
        !has_file_wide_allow(&transport),
        "transport.rs must not use a file-wide inner unreachable_code allow"
    );

    // Count standalone attribute lines only (not prose mentions of them).
    let attr_lines = |src: &str| {
        src.lines()
            .filter(|l| l.trim() == "#[allow(unreachable_code)]")
            .count()
    };

    // Derivation (TC-107-001/003): keepalive.rs annotates exactly the 3
    // Infallible ConnectionHandler methods.  Each method signature must be
    // directly preceded (within a small window) by the method-scoped allow.
    for method in [
        "fn on_connection_handler_event",
        "fn on_behaviour_event",
        "fn on_connection_event",
    ] {
        let pos = keepalive
            .find(method)
            .unwrap_or_else(|| panic!("keepalive.rs must contain {method}"));
        let window = &keepalive[pos.saturating_sub(220)..pos];
        assert!(
            window.contains("#[allow(unreachable_code)]"),
            "{method} must be directly annotated with #[allow(unreachable_code)]"
        );
    }
    // Derivation (TC-107-003): exactly 3 allows in keepalive.rs (one per
    // handler method, none elsewhere).
    assert_eq!(
        attr_lines(&keepalive),
        3,
        "keepalive.rs must carry exactly 3 method-scoped allows"
    );

    // Derivation (TC-107-003): transport.rs scopes its allow strictly to the
    // `mod behaviour` wrapping #[derive(NetworkBehaviour)] pub struct
    // SbBehaviour (libp2p-swarm-derive 0.35.1 does not forward struct
    // attributes onto its generated impl), with a re-export keeping the
    // public paths stable.
    assert!(
        transport.contains("#[allow(unreachable_code)]\nmod behaviour {"),
        "transport.rs must wrap the SbBehaviour derive in an allowed module"
    );
    assert!(
        transport.contains("pub use behaviour::{SbBehaviour, SbBehaviourEvent};"),
        "transport.rs must re-export SbBehaviour/SbBehaviourEvent from the module"
    );
    // Derivation (TC-107-003): the module allow is the ONLY allow attribute
    // in transport.rs (counted as a standalone attribute line).
    assert_eq!(
        attr_lines(&transport),
        1,
        "transport.rs must carry exactly 1 module-scoped allow"
    );
}

// =============================================================================
// #16 (SE Run #1692 Chunk 5), re-baselined #29 (SE Run #1715 Chunk 4) —
// TC-016-035: v0.10.1 packaging, zero new client deps in sb, zero git
// dependencies, and the Git-free release-tarball install one-liner in the
// README.
// =============================================================================

/// TC-016-035 (AC9): packaging + docs gate.
///
/// * `cargo package -p starbitrage --list` includes DESIGN.md and all SEVEN
///   `web/*` embedded assets (the landing page + visualizer serve from the
///   packaged crate; RE-BASELINE #29 Chunk 4 adds `web/galaxy.html` and
///   `web/landing.js`).
/// * `sb/Cargo.toml` gains ZERO web deps (no axum / tokio-tungstenite — the
///   CLI stays thin).
/// * `Cargo.lock` carries zero `git+` sources.
/// * `README.md` documents the Git-free release-tarball install command
///   (hosts with Git < 2.42 cannot clone a `object-format=sha256` repo).
#[test]
fn tc_016_035_packaging_and_tarball_docs_gate() {
    let root = workspace_dir();

    // ---- 1. cargo package --list includes the landing + visualizer surface ----
    let output = std::process::Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()))
        .args(["package", "-p", "starbitrage", "--list", "--allow-dirty"])
        .current_dir(&root)
        .output()
        .expect("run cargo package --list");
    assert!(
        output.status.success(),
        "cargo package -p starbitrage --list failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let listing = String::from_utf8_lossy(&output.stdout);
    for file in [
        "DESIGN.md",
        "web/index.html",
        "web/galaxy.html",
        "web/landing.js",
        "web/styles.css",
        "web/math.js",
        "web/app.js",
        "web/favicon.svg",
    ] {
        assert!(
            listing.contains(file),
            "packaged starbitrage crate must include {file}; got:\n{listing}"
        );
    }

    // ---- 2. sb/Cargo.toml: zero web dependencies ----
    let sb_toml = read_file("sb/Cargo.toml");
    for banned in ["axum", "tokio-tungstenite", "tungstenite", "tower-http"] {
        assert!(
            !sb_toml.contains(banned),
            "sb/Cargo.toml must not depend on {banned} (the CLI stays thin)"
        );
    }

    // ---- 3. Cargo.lock: zero git dependencies ----
    let lock = read_file("Cargo.lock");
    assert!(
        !lock.contains("git+"),
        "Cargo.lock must carry zero git+ sources"
    );

    // ---- 4. README carries the Git-free tarball one-liner ----
    // RE-BASELINE (#29 Chunk 4 / SE #1715): the one-liner tracks the
    // v0.10.1 release tarball.
    let readme = read_file("README.md");
    for needle in [
        "curl -fsSL https://github.com/RogueSignalio/starbitrage/archive/refs/tags/v0.10.1.tar.gz",
        "cd starbitrage-0.10.1",
        "./install.sh -y",
        "object-format=sha256",
    ] {
        assert!(
            readme.contains(needle),
            "README.md must document the Git-free tarball install ({needle:?})"
        );
    }
    // INSTALL.md mirrors the one-liner.
    let install_md = read_file("INSTALL.md");
    assert!(
        install_md.contains("v0.10.1.tar.gz"),
        "INSTALL.md must document the release tarball"
    );
    assert!(
        install_md.contains("starbitrage-0.10.1"),
        "INSTALL.md must document the unpacked release directory"
    );
    // README documents [web] / --web / --web-listen.
    for needle in ["[web]", "--web", "--web-listen", "listen_addr", "cors_origins"] {
        assert!(
            readme.contains(needle),
            "README.md must document the visualizer config ({needle:?})"
        );
    }
}

// =============================================================================
// SE run #1715 Chunk 2 (#31): TC-031-002/003 — repo-wide zero-legacy CLI
// subcommand hint guard (pure Rust word-boundary scanner + kill-checks).
// =============================================================================

/// TC-031-002/003 (#31): pure Rust word-boundary scanner — ZERO new crate
/// dependencies (no `regex`; `Cargo.lock` stays lean and the `tc_112_011`
/// self-audit stays clean).
///
/// Returns the 1-based line numbers in `text` carrying a legacy CLI
/// subcommand hint: the pre-0.9 two-letter binary token (assembled at
/// runtime via `concat!("t", "w")` so this file's own source carries no bare
/// legacy literal), case-insensitively, bounded before by a line start or a
/// non-alphanumeric/underscore byte, followed by one or more ASCII
/// whitespace characters and one of the `system` / `node` / `init`
/// subcommand words, itself followed by a word boundary — scanning BOTH
/// code and comments.
fn find_legacy_cli_subcommand_hints(text: &str) -> Vec<usize> {
    let legacy = concat!("t", "w");
    let subcommands = ["system", "node", "init"];
    let mut hits: Vec<usize> = Vec::new();
    for (line_idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.to_ascii_lowercase();
        let bytes = line.as_bytes();
        let mut from = 0usize;
        while let Some(rel) = line[from..].find(legacy) {
            let at = from + rel;
            let after = at + legacy.len();
            // Word boundary BEFORE the token: line start or a preceding
            // byte that is neither alphanumeric nor `_` (embedded letter
            // runs inside identifiers or base64 blobs never match).
            let bounded_before =
                at == 0 || !(bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_');
            // One or more ASCII whitespace bytes AFTER the token (an
            // underscore join, e.g. `tw_node_status`, is NOT a hint).
            let mut kw = after;
            while kw < bytes.len() && bytes[kw].is_ascii_whitespace() {
                kw += 1;
            }
            if bounded_before && kw > after {
                for sub in subcommands {
                    if line[kw..].starts_with(sub) {
                        let end = kw + sub.len();
                        let bounded_after = end == bytes.len()
                            || !(bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_');
                        // Record each offending line once, even if it
                        // carries several legacy hints.
                        if bounded_after && hits.last().copied() != Some(line_idx + 1) {
                            hits.push(line_idx + 1);
                        }
                    }
                }
            }
            from = at + 1;
        }
    }
    hits
}

/// Recursively collect `path:line` offender records for every `ext` file
/// under `dir` carrying a legacy CLI subcommand hint (TC-031-002 walk
/// helper — mirrors the stack-based recursive walk in `tc_123_006`).
fn collect_legacy_cli_hint_offenders(dir: &std::path::Path, ext: &str, offenders: &mut Vec<String>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", d.display()))
        {
            let entry = entry.expect("valid dir entry");
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if path.extension().and_then(|e| e.to_str()) != Some(ext) {
                continue;
            }
            let content = std::fs::read_to_string(&path)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", path.display()));
            for line in find_legacy_cli_subcommand_hints(&content) {
                offenders.push(format!("{}:{}", path.display(), line));
            }
        }
    }
}

/// TC-031-002 (#31, [ANTI-REGR]): repo-wide zero-legacy CLI subcommand hint
/// guard — every `.rs` file under `src/` and `sb/` plus every `.sh` file
/// under `tests/scripts/` (code AND comments) carries ZERO occurrences of
/// the legacy pre-0.9 two-letter binary token followed by a `system` /
/// `node` / `init` subcommand word, and `sb/src/main.rs` carries zero
/// legacy `tw-test-*` temp-dir prefixes (replaced with `sb-test-*`).
#[test]
fn tc_031_zero_legacy_tw_cli_subcommand_hints() {
    // ---- TC-031-003 positive kill-probes (the scanner MUST catch them) ----
    // Every probe is assembled at runtime so this file's own source stays
    // free of bare legacy literals.
    let tw = concat!("t", "w");
    let positives = [
        format!("Run `{tw} system generate` to create your first candidate."),
        format!("Poll with: {tw} system status req-1"),
        format!("Usage: {tw}   init --data-dir /tmp/x"), // multi-space
        format!("Check {tw} node status"),
    ];
    for probe in &positives {
        let hits = find_legacy_cli_subcommand_hints(probe);
        assert!(
            !hits.is_empty(),
            "K3: the scanner must catch the legacy hint in: {probe:?}"
        );
    }

    // ---- TC-031-003 benign negative probes (zero false positives) ----
    let negatives = [
        // `tw` embedded inside `between` — the word boundary before must fail.
        "distance between systems in light-years",
        // `tw` embedded inside `network` — never a hint.
        "local network node status",
        // `tw` embedded inside `software` — never a hint.
        "software init sequence",
        // The canonical `sb` CLI spellings — never a hint.
        "sb system generate && sb node status && sb init --data-dir .",
        // The word `two` — the token must be exactly 2 letters + whitespace.
        "two systems orbiting",
    ];
    for benign in &negatives {
        let hits = find_legacy_cli_subcommand_hints(benign);
        assert!(
            hits.is_empty(),
            "K3: the scanner must not false-positive on: {benign:?} (hits: {hits:?})"
        );
    }

    // ---- TC-031-002 repo-wide walk ----
    let root = workspace_dir();
    let mut offenders: Vec<String> = Vec::new();
    collect_legacy_cli_hint_offenders(&root.join("src"), "rs", &mut offenders);
    collect_legacy_cli_hint_offenders(&root.join("sb"), "rs", &mut offenders);
    collect_legacy_cli_hint_offenders(&root.join("tests").join("scripts"), "sh", &mut offenders);
    assert!(
        offenders.is_empty(),
        "legacy CLI subcommand hints must not appear in src/, sb/, or tests/scripts/ \
         (TC-031-002): {offenders:?}"
    );

    // ---- TC-031-002 addendum: zero legacy temp-dir prefixes in sb/src/main.rs ----
    let sb_main = read_file("sb/src/main.rs");
    let legacy_temp = concat!("t", "w", "-test-");
    assert!(
        !sb_main.contains(legacy_temp),
        "sb/src/main.rs must carry no legacy `{legacy_temp}*` temp-dir prefixes \
         (replaced with `sb-test-*`, TC-031-002)"
    );
}
 
