#!/usr/bin/env bash
# TC-88-008: systemctl --user show-environment reporting the variable is detected.
# Derivation: AC§88 existing-source detection matrix + C9 mock fidelity.
set -euo pipefail
cd "$(dirname "$0")/../.."
source "$(dirname "$0")/installer-test-common.sh"

T=$(mktemp -d)
MOCK_BIN=$(mktemp -d)
trap 'rm -rf "$T" "$MOCK_BIN" "$FAKE_HOME"' EXIT

# Pre-seed the mock show-environment response.
printf 'STARBITRAGE_KEYSTORE_PASSPHRASE=mock-env-pass\n' > "$FAKE_HOME/environment"

sb_install_mock_sbd "$MOCK_BIN/sbd"
sb_install_mock_make "$MOCK_BIN/make" "$MOCK_BIN/sbd"

# Mock cargo/rustc so install.sh does not try to auto-install Rust.
printf '#!/bin/sh\nexit 0\n' > "$MOCK_BIN/cargo"
chmod +x "$MOCK_BIN/cargo"
printf '#!/bin/sh\n[ "$1" = "--version" ] && echo "rustc 1.85.0 (abc1234 2025-03-01)"\nexit 0\n' > "$MOCK_BIN/rustc"
chmod +x "$MOCK_BIN/rustc"

PATH="$MOCK_BIN:$MOCK_SYSTEMCTL_DIR:$PATH" \
    ./install.sh -y --prefix="$T/usr" >/dev/null 2>&1

[ ! -f "$FAKE_HOME/.config/starbitrage/keystore.pass" ] || { echo "FAIL: created keystore.pass despite show-environment source"; exit 1; }
# The mock should have been asked for the environment.
grep -q 'show-environment' "$SYSTEMCTL_LOG" || { echo "FAIL: systemctl show-environment was not queried"; exit 1; }

echo "PASS: TC-88-008"
