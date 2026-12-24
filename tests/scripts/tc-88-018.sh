#!/usr/bin/env bash
# TC-88-018: Verification fails loudly when simulated crash loop (NRestarts > 0).
# Derivation: AC§88 negative-path test for the exact failure mode.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Simulate a crash loop.
printf '3\n' > "$FAKE_HOME/sbd-restarts"
export TW_VERIFY_SECONDS=2

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >"$FAKE_HOME/install.out" 2>&1 \
    && { echo "FAIL: expected non-zero exit on crash loop"; exit 1; } || RC=$?

[ "$RC" -ne 0 ] || { echo "FAIL: exit code $RC (expected non-zero)"; exit 1; }
cat "$FAKE_HOME/install.out" | grep -qi 'journalctl' || { echo "FAIL: missing journalctl guidance"; exit 1; }

echo "PASS: TC-88-018"
