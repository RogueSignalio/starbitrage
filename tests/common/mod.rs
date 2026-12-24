//! Shared integration-test support helpers.
//!
//! This module is imported by each integration-test binary via `mod common;`.
//! It intentionally avoids any `#[test]` items of its own so that it does not
//! produce an extra empty test binary.
//!
//! #123 / TC-123-001..003: the `sb` CLI is a workspace MEMBER binary, so
//! Cargo never sets `CARGO_BIN_EXE_sb` for these root-package test binaries,
//! and assert_cmd's `legacy_cargo_bin` fallback guesses the target layout
//! from `current_exe()` — which panics under Cargo 1.100+ build-dir
//! layouts.  Every helper below resolves `sb` from the authoritative
//! `CARGO_BIN_EXE_sbd` sibling path instead (the exact path Cargo itself
//! baked for this test run), honoring `CARGO_TARGET_DIR`, `--target-dir`,
//! `.cargo/config.toml` `build.target-dir`, and `--release`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

/// The build profile ("debug" or "release") this test binary was compiled
/// with.
///
/// Returns: the profile directory name.
///
/// WHY `cfg!(debug_assertions)`: Cargo sets it per-target and it flips
/// exactly with the debug/release profile selection, including under
/// `cargo test --release`.
fn build_profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    }
}

/// The profile directory (`<target-root>/<profile>/`) containing this test
/// binary's `sbd` sibling — the authoritative location Cargo baked into
/// `CARGO_BIN_EXE_sbd` for THIS invocation.
///
/// Returns: that directory. Panics only if the baked path has no parent
/// (impossible for a Cargo-built layout).
fn sbd_profile_dir() -> PathBuf {
    Path::new(env!("CARGO_BIN_EXE_sbd"))
        .parent()
        .expect("CARGO_BIN_EXE_sbd always carries at least a profile-dir parent")
        .to_path_buf()
}

/// Build the `sb` workspace-member binary exactly once per test-binary
/// process, anchored to the SAME target root as this run's `sbd` sibling.
///
/// Side effects: spawns `cargo build -p sb --bins` (capped at 2 build jobs —
/// shared host), prints a `[test-harness]` progress line, and panics with the
/// full build output on failure.  Running unconditionally inside the
/// `OnceLock` also refreshes a STALE `sb` after edits to `sb/src/main.rs`
/// (a fast no-op when already fresh).
fn build_sb_once() {
    static GUARD: OnceLock<()> = OnceLock::new();
    GUARD.get_or_init(|| {
        let profile = build_profile();
        eprintln!("[test-harness] building sb (profile={profile})");

        let mut cmd = Command::new("cargo");
        cmd.arg("build").arg("-p").arg("sb").arg("--bins");
        // WHY an anchored --target-dir: `cargo test --workspace
        // --target-dir <custom>` (the CLI flag) does NOT export
        // CARGO_TARGET_DIR into this test process, so an unanchored child
        // `cargo build` would write ./target/<profile>/sb while
        // CARGO_BIN_EXE_sbd points into <custom>/<profile>/.  Deriving the
        // root from the baked sbd sibling path covers every invocation
        // mode (env var, CLI flag, config file, --release) in one shot.
        if let Some(root) = sbd_profile_dir().parent() {
            cmd.arg("--target-dir").arg(root);
        }
        // WHY --release passthrough: this test binary may have been built
        // via `cargo test --release`; `sb` must land in the matching
        // profile dir next to `sbd`.
        if profile == "release" {
            cmd.arg("--release");
        }
        // WHY CARGO_BUILD_JOBS=2: the host is shared; unbounded parallel
        // rustc jobs from a nested cargo build would starve the outer
        // test run (#123 hard-verification rule).
        cmd.env("CARGO_BUILD_JOBS", "2");
        cmd.current_dir(env!("CARGO_MANIFEST_DIR"));

        let output = cmd
            .output()
            .unwrap_or_else(|e| panic!("failed to execute cargo build -p sb: {e}"));
        assert!(
            output.status.success(),
            "cargo build -p sb failed (profile={profile})\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    });
}

/// Ensure the `sb` workspace binary is built exactly once per test-binary
/// process, profile-matched to the profile the current test binary was
/// built with (legacy entry point kept for existing callers).
#[allow(dead_code)]
pub fn ensure_sb_built() {
    build_sb_once();
}

/// Locate this test run's `sb` workspace-member binary (#123).
///
/// Returns: the resolved `sb` executable path, cached once per process.
/// Side effects: may spawn one anchored `cargo build -p sb --bins` (see
/// [`build_sb_once`]) when the binary does not exist yet.
///
/// Resolution order (TC-123-001..003):
/// 1. `CARGO_BIN_EXE_sb` — Cargo sets it only for binaries of the package
///    the test target belongs to (i.e. inside the `sb` package itself);
///    honored when set AND existing on disk.
/// 2. The `sb` sibling of this package's `sbd` binary: the parent dir of
///    `CARGO_BIN_EXE_sbd` joined with `sb<EXE_SUFFIX>` — the authoritative
///    `<target-root>/<profile>/` location for THIS invocation.
/// 3. If the sibling does not exist yet (e.g. standalone
///    `cargo test --test test_cases` after `sb` was cleaned), build it on
///    demand via `cargo build -p sb --bins` (target-root-anchored,
///    2 jobs) and assert the binary exists afterwards.
#[allow(dead_code)]
pub fn sb_bin_path() -> PathBuf {
    static CACHE: OnceLock<PathBuf> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            // Step 1: genuine per-package env override (defensive for
            // future importers of this module from `sb`-package targets).
            if let Some(set) = std::env::var_os("CARGO_BIN_EXE_sb") {
                let baked = PathBuf::from(set);
                if baked.is_file() {
                    return baked;
                }
                // WHY fall through: a stale or inapplicable value must
                // never shadow the authoritative sibling resolution.
            }
            // Step 2: the sbd-sibling path — the same profile directory
            // this test binary's `sbd` sibling lives in.
            let sibling =
                sbd_profile_dir().join(format!("sb{}", std::env::consts::EXE_SUFFIX));
            if sibling.is_file() {
                return sibling;
            }
            // Step 3: on-demand anchored build (TC-123-002: single-target
            // `cargo test --test test_cases` without `--workspace`, or a
            // cleaned `sb`).
            build_sb_once();
            assert!(
                sibling.is_file(),
                "cargo build -p sb --bins did not produce {}",
                sibling.display()
            );
            sibling
        })
        .clone()
}